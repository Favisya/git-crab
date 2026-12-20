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
                # The work item drawer can still be loading when the next
                # navigation starts. Read only the board app's own responses.
                data = res.request.post_data or ""
                if not res.url.endswith("/api/graphql") or not any(
                    key in data for key in ("Board", "CreateIssue", "issueMoveList")
                ):
                    return
                if not res.ok:
                    errors.append(res.status)
                    return
                payload = res.json()
                for reply in payload if isinstance(payload, list) else [payload]:
                    errors.extend(e["message"] for e in reply.get("errors", []))

            browser = driver.chromium.launch(executable_path=env["CHROMIUM"])
            page = browser.new_page(locale="en-US")

            def submit(button, operation):
                with page.expect_response(
                    lambda res: res.url.endswith("/api/graphql")
                    and operation in (res.request.post_data or "")
                ) as saved:
                    button.click()
                assert saved.value.ok and saved.value.json() and not errors, errors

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
            main.get_by_test_id("addNewColumnButton").click()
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
            assert not errors, errors
            browser.close()
    print("PASS: CE issue boards, default board, label lists, creation, collapse, filtering and private access")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-boards-") as directory:
        exercise(Path(directory), os.environ.copy())
