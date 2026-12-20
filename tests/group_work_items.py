"""CE group work items use the visible projects of a namespace and its subgroups."""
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

            def graphql(query):
                code, raw = smoke.api(base, "/api/graphql", "Bearer " + token, "POST", {"query": query})
                payload = json.loads(raw)
                assert code == 200 and not payload.get("errors"), payload
                return payload["data"]

            group = create("groups", name="Planning", path="planning")
            child = create("groups", name="Tools", path="tools", parent_id=group["id"])
            project = create("projects", namespace_id=group["id"], name="demo")
            nested = create("projects", namespace_id=child["id"], name="nested")
            extra = create("projects", name="outside")
            label = create(f"groups/{group['id']}/labels", name="Triage", color="#28548a")
            for p, title, labels in [
                (project, "Review interface", label["name"]),
                (nested, "Nested issue", ""),
                (extra, "Outside issue", ""),
            ]:
                create(f"projects/{p['id']}/issues", title=title, labels=labels)
            url = "/groups/planning/-/work_items"
            assert smoke.api(base, url)[0] == 404
            summary = graphql('''{
              namespace(fullPath:"planning") {
                workItems(includeDescendants:true) { count nodes { iid title } }
                metadata { ... on GroupNamespaceMetadata { hasProjects } }
                projects(includeSubgroups:true, includeSiblingProjects:true,
                         sort:ACTIVITY_DESC, includeArchived:false, withIssuesEnabled:true) {
                  nodes { fullPath }
                }
              }
            }''')["namespace"]
            assert summary["metadata"]["hasProjects"]
            assert summary["workItems"]["count"] == 2
            assert {row["title"] for row in summary["workItems"]["nodes"]} == {"Review interface", "Nested issue"}
            assert {row["fullPath"] for row in summary["projects"]["nodes"]} == {
                "planning/demo", "planning/tools/nested",
            }
            choices = graphql('''query searchLabels($searchIn:[LabelSearchFieldList!]! = [TITLE, DESCRIPTION]) {
              group(fullPath:"planning") {
                labels(searchTerm:"tri", includeDescendantGroups:true, searchIn:$searchIn) { nodes { title } }
              }
            }''')
            assert choices["group"]["labels"]["nodes"] == [{"title": "Triage"}]
            result = graphql('''mutation {
              workItemUserPreferenceUpdate(input:{namespacePath:"planning", sort:TITLE_ASC}) {
                errors userPreferences { sort }
              }
            }''')["workItemUserPreferenceUpdate"]
            assert result == {"errors": [], "userPreferences": {"sort": "TITLE_ASC"}}
            saved = graphql('''{
              currentUser {
                group:workItemPreferences(namespacePath:"planning"){sort}
                project:workItemPreferences(namespacePath:"planning/demo"){sort}
              }
            }''')["currentUser"]
            assert saved == {"group": {"sort": "TITLE_ASC"}, "project": None}

            browser = driver.chromium.launch(executable_path=env["CHROMIUM"])
            page = browser.new_page(locale="en-US")
            work_item_session.sign_in(page, base, "owner", work_item_session.password(env, "owner"))
            errors = []
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.goto(base + url)
            expect(page.locator("body")).to_have_attribute("data-page", "groups:work_items:index")
            main = page.locator("main")
            expect(main).to_contain_text("Review interface")
            expect(main).to_contain_text("Nested issue")
            expect(main).not_to_contain_text("Outside issue")
            page.goto(base + url.replace("/work_items", "/issues") + "?label_name%5B%5D=Triage")
            expect(main.get_by_test_id("issuable-search-container")).to_contain_text("Triage")
            expect(main).to_contain_text("Review interface")
            expect(main).not_to_contain_text("Nested issue")
            page.goto(base + url + "?search=Nested")
            expect(main).to_contain_text("Nested issue")
            expect(main).not_to_contain_text("Review interface")
            assert not errors, errors
            browser.close()
    print("PASS: CE group work items, descendant projects, private access, preferences, aliases and filters")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-group-work-items-") as directory:
        exercise(Path(directory), os.environ.copy())
