"""Exercise the CE project and group issue boards against a disposable GitCrab."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright

import smoke
import work_item_session


def exercise(root, env):
    with smoke.cluster(root, env) as db:
        env = env | {"DATABASE_URL": db}
        tokens = {
            user: smoke.run(smoke.BINARY, "create-user", user, env=env).stdout.decode().strip()
            for user in ("owner", "outsider")
        }
        with smoke.application(root, env) as base, sync_playwright() as driver:
            def call(path, body=None, user="owner", status=None):
                method = "POST" if body is not None else "GET"
                code, raw = smoke.api(base, path, "Bearer " + tokens[user], method, body)
                assert code == (status or (201 if body else 200)), (path, code)
                return json.loads(raw)

            group = call("/api/v4/groups", {"name": "Planning", "path": "planning"})
            project = call("/api/v4/projects", {
                "namespace_id": group["id"], "name": "demo", "initialize_with_readme": True,
            })
            path = "/api/v4/projects/" + str(project["id"])
            board_path = "/planning/demo/-/boards"
            call(path + "/issues", {"title": "Original card"})
            call(path + "/labels", {"name": "Triage", "color": "#2456aa"})

            # CE creates one default board on first visit, even for simultaneous loads.
            def visit(_):
                return smoke.api(base, board_path, "Bearer " + tokens["owner"])[0]
            with ThreadPoolExecutor(max_workers=3) as pool:
                assert list(pool.map(visit, range(3))) == [200, 200, 200]
            boards = call(path + "/boards")
            assert [b["name"] for b in boards] == ["Development"]
            board_id = str(boards[0]["id"])

            errors = []

            def response(res):
                if res.url.endswith("/api/graphql") and not res.ok:
                    errors.append(res.status)

            browser = driver.chromium.launch(executable_path=env["CHROMIUM"])
            page = browser.new_page(locale="en-US")

            def submit(button, operation):
                with page.expect_response(
                    lambda res: res.url.endswith("/api/graphql")
                    and operation in (res.request.post_data or "")
                ) as saved:
                    button.click()
                reply = saved.value.json()
                assert saved.value.ok and not reply.get("errors"), reply
                assert not any(result.get("errors") for result in reply["data"].values()), reply

            work_item_session.sign_in(page, base, "owner", work_item_session.password(env, "owner"))
            page.on("response", response)
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.goto(base + board_path)
            expect(page.locator("body")).to_have_attribute("data-page", "projects:boards:index")
            main = page.locator("main")
            cards = main.get_by_test_id("board-card")
            expect(cards).to_have_count(1)
            expect(cards.first).to_contain_text("Original card")
            main.get_by_test_id("boards-create-list").filter(visible=True).first.click()
            main.locator("#board-value-dropdown").click()
            page.get_by_role("option", name="Triage").click()
            submit(main.get_by_test_id("addNewColumnButton"), "createBoardList")
            triage = main.get_by_test_id("board-list").filter(has_text="Triage")
            expect(triage).to_be_visible()
            for title in ("Created on board", "Second card"):
                triage.get_by_test_id("new-issue-btn").click()
                triage.locator('input[name="issue_title"]').fill(title)
                submit(triage.get_by_test_id("create-button"), "CreateIssue")
                expect(triage.get_by_test_id("board-card").first).to_contain_text(title)
                # CE opens the newly created work item in a contextual panel.
                page.goto(base + board_path)
                expect(triage.get_by_test_id("board-card").first).to_contain_text(title)
            expect(cards).to_have_count(3)
            # SortableJS tracks the pointer between columns during a drag.
            closed = main.get_by_test_id("board-list").filter(has_text="Closed")
            source = cards.filter(has_text="Original card").bounding_box()
            target = closed.get_by_test_id("tree-root-wrapper").bounding_box()
            with page.expect_response(lambda r: "issueMoveList" in (r.request.post_data or "")) as moved:
                page.mouse.move(source["x"] + 30, source["y"] + 40)
                page.mouse.down()
                page.mouse.move(source["x"] + 105, source["y"] + 70, steps=8)
                page.mouse.move(target["x"] + 70, target["y"] + 60, steps=22)
                page.mouse.move(target["x"] + 105, target["y"] + 90, steps=8)
                page.mouse.up()
            assert not moved.value.json()["data"]["issuableMoveList"]["errors"]
            expect(closed.get_by_test_id("board-card")).to_contain_text("Original card")
            assert call(path + "/issues/1")["state"] == "closed"
            assert {row["title"] for row in call(path + "/issues?labels=Triage")} == {
                "Created on board", "Second card",
            }
            lists = call(path + "/boards/" + board_id + "/lists")
            assert [row["label"]["name"] for row in lists] == ["Triage"]
            list_id = "gid://gitlab/List/" + str(lists[0]["id"])
            query = {
                "query": "query($id:ListID!){boardList(id:$id){id collapsed issuesCount}}",
                "variables": {"id": list_id},
            }
            submit(triage.get_by_test_id("board-title-caret"), "UpdateBoardList")
            expect(triage.get_by_test_id("board-title-caret")).to_have_attribute("aria-label", "Expand")
            page.reload()
            expect(triage.get_by_test_id("board-title-caret")).to_have_attribute("aria-label", "Expand")
            detail = call("/api/graphql", query, status=200)["data"]["boardList"]
            assert detail == {"id": list_id, "collapsed": True, "issuesCount": 2}
            assert call("/api/graphql", query, user="outsider", status=200)["data"]["boardList"] is None
            page.goto(base + board_path + "/" + board_id + "?search=Original")
            expect(page.locator("body")).to_have_attribute("data-page", "projects:boards:show")
            expect(cards).to_have_count(1)
            expect(cards.first).to_contain_text("Original card")
            page.goto(base + "/groups/planning/-/boards")
            expect(page.locator("body")).to_have_attribute("data-page", "groups:boards:index")
            expect(cards).to_have_count(3)
            main.get_by_test_id("new-issue-btn").first.click()
            main.locator('input[name="issue_title"]').fill("Group issue")
            main.get_by_test_id("project-select-dropdown").click()
            page.get_by_role("option", name="Planning / demo").click()
            submit(main.get_by_test_id("create-button"), "CreateIssue")
            expect(main).to_contain_text("Group issue")
            assert call(path + "/issues/4")["title"] == "Group issue"
            assert not errors, errors
            browser.close()
    print("PASS: CE project and group boards, labels, inline creation, drag, collapse, filters and access")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-boards-") as directory:
        exercise(Path(directory), os.environ.copy())
