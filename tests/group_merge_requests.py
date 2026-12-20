"""CE group merge requests use only readable projects in the selected namespace."""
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
        token = smoke.run(smoke.BINARY, "create-user", "owner", env=env).stdout.decode().strip()
        with smoke.application(root, env) as base, sync_playwright() as driver:
            def create(collection, **fields):
                code, raw = smoke.api(base, "/api/v4/" + collection, "Bearer " + token, "POST", fields)
                assert code == 201, (collection, code)
                return json.loads(raw)

            def graphql(query, variables=None):
                code, raw = smoke.api(base, "/api/graphql", "Bearer " + token, "POST",
                                      {"query": query, "variables": variables or {}})
                payload = json.loads(raw)
                assert code == 200 and not payload.get("errors"), payload
                return payload["data"]

            group = create("groups", name="Research", path="research")
            child = create("groups", name="Tools", path="tools", parent_id=group["id"])
            for namespace, title in [(group, "Direct change"), (child, "Nested change"), (None, "Outside change")]:
                options = {"namespace_id": namespace["id"]} if namespace else {}
                project = create("projects", name="demo", initialize_with_readme=True, **options)
                scope = f"projects/{project['id']}"
                create(scope + "/repository/files/change", branch="topic", start_branch="main",
                       content="change", commit_message=title)
                create(scope + "/merge_requests", title=title, source_branch="topic", target_branch="main")

            url = "/groups/research/-/merge_requests"
            assert smoke.api(base, url)[0] == 404
            listing = """query($after: String) {
              group(fullPath:"research") {
                direct:mergeRequests(state:opened) { count }
                matches:mergeRequests(includeSubgroups:true,search:"Nested",in:[TITLE],
                  sourceBranches:["topic"],targetBranches:["main"]) { count }
                all:mergeRequests(includeSubgroups:true,sort:TITLE_ASC,first:1,after:$after) {
                  count nodes { title } pageInfo { endCursor hasNextPage }
                }
              }
            }"""
            data = graphql(listing)["group"]
            assert data["direct"]["count"] == data["matches"]["count"] == 1
            first = data["all"]
            assert first["count"] == 2 and first["pageInfo"]["hasNextPage"]
            assert first["nodes"][0]["title"] == "Direct change"
            second = graphql(listing, {"after": first["pageInfo"]["endCursor"]})["group"]["all"]
            assert second["nodes"][0]["title"] == "Nested change" and not second["pageInfo"]["hasNextPage"]

            browser = driver.chromium.launch(executable_path=env["CHROMIUM"])
            page = browser.new_page(locale="en-US")
            work_item_session.sign_in(page, base, "owner", work_item_session.password(env, "owner"))
            errors = []
            page.on("pageerror", lambda error: errors.append(str(error)))
            expect.set_options(timeout=30000)
            with page.expect_response(lambda r: r.url == base + "/-/track_namespace_visits") as visit:
                page.goto(base + url)
            assert visit.value.status == 200
            assert graphql("{frecentGroups {fullPath}}")["frecentGroups"] == [{"fullPath": "research"}]
            expect(page.locator("body")).to_have_attribute("data-page", "groups:merge_requests")
            main = page.locator("main")
            expect(main).to_contain_text("Direct change")
            expect(main).to_contain_text("Nested change")
            expect(main).not_to_contain_text("Outside change")
            expect(main).not_to_contain_text("An error occurred while getting merge request counts")
            page.goto(base + url + "?search=Nested")
            expect(main).to_contain_text("Nested change")
            expect(main).not_to_contain_text("Direct change")
            assert not errors, errors
            browser.close()
    print("PASS: CE group merge requests, private access, namespace filters, pagination and search")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-group-merge-requests-") as directory:
        exercise(Path(directory), os.environ.copy())
