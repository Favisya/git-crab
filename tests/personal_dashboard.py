"""Verify personal assignments and to-dos using real PostgreSQL, Git and Chromium."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright
import smoke
import work_item_session


def exercise(root, env):
    with smoke.cluster(root, env) as dsn:
        env = env | {"DATABASE_URL":dsn}
        auth = {}
        tokens = {}
        for user in ("owner","reader","other"):
            tokens[user] = smoke.run(smoke.BINARY,"create-user",user,env=env).stdout.decode().strip()
            auth[user] = smoke.auth(user,tokens[user])
        with smoke.application(root,env) as base:
            def call(user, path, method="GET", body=None, expected=200):
                status, raw = smoke.api(base,path,auth.get(user),method,body)
                assert status == expected, (path,method,status,expected,raw[:100])
                return json.loads(raw) if raw else None
            def graphql(user, query, variables=None):
                payload={"query":query,"variables":variables or {}}
                answer=call(user,"/api/graphql","POST",payload)
                assert not answer.get("errors"),answer.get("errors")
                return answer["data"]
            v4="/api/v4"
            project=call("owner",v4+"/projects","POST",{"name":"team","initialize_with_readme":True},201)
            scope = v4+"/projects/"+str(project["id"])
            member="/api/projects/owner/team/members/reader"
            call("owner",member,"PUT",{"role":"reader"},204)
            reader=call("reader",v4+"/user")["id"]
            issue=call("owner",scope+"/issues","POST",{"title":"Read this change","assignee_id":reader},201)
            issue_path=scope+"/issues/"+str(issue["iid"])
            call("owner",scope+"/repository/files/change","POST",{"branch":"topic","start_branch":"main",
                            "content":"change","commit_message":"Start a review"},201)
            mr=call("owner",scope+"/merge_requests","POST",{"title":"Review topic","source_branch":"topic",
                         "target_branch":"main","assignee_id":reader},201)
            review_path=scope+"/merge_requests/"+str(mr["iid"])
            dashboard="/api/dashboard/assigned-"
            assert [row["target"]["id"] for row in call("reader",dashboard+"issues")] == [issue["id"]]
            assert [row["target"]["id"] for row in call("reader",dashboard+"merge-requests")] == [mr["id"]]
            assert call("owner",dashboard+"issues")==[] and call("other",dashboard+"merge-requests")==[]
            review_counts="""query {
              currentUser {
                assigned: authoredMergeRequests(includeAssigned:true,state:opened,
                  or:{reviewerWildcard:NONE,onlyReviewerUsername:"GitLabDuo"}) { count }
                reviews: reviewRequestedMergeRequests(state:opened,
                  reviewStates:[UNREVIEWED,REVIEW_STARTED,UNAPPROVED]) { count }
              }
              mergeRequests(assigneeUsernames:["reader"],state:opened) { count }
            }"""
            reviews=graphql("reader",review_counts)
            assert reviews["currentUser"]=={"assigned":{"count":1},"reviews":{"count":0}}
            assert reviews["mergeRequests"]["count"]==1
            assert graphql("other",review_counts)["mergeRequests"]["count"]==0
            call(None,v4+"/todos",expected=401)
            # Finish the automatic assignments before exercising independent manual reminders.
            automatic=call("reader",v4+"/todos?action=assigned")
            assert {t["target_type"] for t in automatic} == {"Issue","MergeRequest"}
            todo_counts="""query {
              currentUser {
                assigned: todos(state:[pending],action:[assigned]) { count(limit: 5) }
                pending: todos(state:[pending],type:[ISSUE,MERGEREQUEST]) { count }
              }
            }"""
            counts=graphql("reader",todo_counts)["currentUser"]
            assert counts["assigned"]["count"]==2 and counts["pending"]["count"]==2
            # A different account must not be able to resolve even one known ID.
            resolve="""mutation bulkResolveTodos($ids:[TodoID!]!) {
              todoResolveMany(input:{ids:$ids}) { todos { id state } errors }
            }"""
            ids={"ids":["gid://gitlab/Todo/"+str(item["id"]) for item in automatic]}
            assert graphql("other",resolve,ids)["todoResolveMany"]["todos"]==[]
            assert graphql("reader",todo_counts)["currentUser"]==counts
            for item in automatic:
                call("reader",v4+"/todos/"+str(item["id"])+"/mark_as_done","POST",expected=201)
            def race(_):
                return smoke.api(base,issue_path+"/todo",auth["reader"],"POST")[0]
            with ThreadPoolExecutor(max_workers=4) as executor:
                assert sorted(executor.map(race,range(4))) == [201,304,304,304]
            todos = v4+"/todos"
            task=call("reader",todos)[0]
            assert task["target"]["iid"]==issue["iid"] and task["action_name"]=="marked"
            call("other",todos+"/"+str(task["id"])+"/mark_as_done","POST",expected=404)
            assert call("other",todos)==[]
            call("reader",scope+"/issues/99999/todo","POST",expected=404)
            with sync_playwright() as driver:
                expect.set_options(timeout=30000)
                browser=driver.chromium.launch(executable_path=env.get("CHROMIUM"))
                context=browser.new_context(locale="en-US")
                page=context.new_page()
                work_item_session.sign_in(page, base, "reader", work_item_session.password(env,"reader"))
                page.get_by_test_id("issues-shortcut-button").filter(visible=True).click()
                page.get_by_role("link",name="Read this change",exact=True).click()
                expect(page.get_by_role("heading",name="Read this change",exact=False)).to_be_visible()
                page.get_by_test_id("merge-requests-shortcut-button").filter(visible=True).click()
                expect(page.locator("body")).to_have_attribute("data-page","dashboard:merge_requests")
                review=page.get_by_test_id("merge-request").get_by_role("link",name="Review topic",exact=True)
                expect(review).to_be_visible()
                review.click()
                # CE resolves the pending reminder after the MR sidebar first renders.
                page.wait_for_url(base+"/owner/team/-/merge_requests/1",wait_until="networkidle")
                page.get_by_role("button",name="Add to To-Do List",exact=True).click()
                expect(page.get_by_role("button",name="Mark as done",exact=True)).to_be_visible()
                page.get_by_test_id("todos-shortcut-button").filter(visible=True).click()
                expect(page.locator("body")).to_have_attribute("data-page", "dashboard:todos:index")
                # The earlier assignment and the manual reminder share a title.
                reminder=call("reader", todos+"?type=MergeRequest&action=marked")[0]
                row=page.get_by_test_id("todo-item-gid://gitlab/Todo/"+str(reminder["id"]))
                expect(row).to_contain_text("Review topic")
                pending=page.get_by_test_id("pending-todos-count")
                expect(pending).to_have_text("2")
                row.get_by_role("button", name="Snooze...").click()
                row.get_by_role("button", name="For one hour").click()
                expect(pending).to_have_text("1")
                page.get_by_role("tab", name="Snoozed").click()
                row.get_by_test_id("un-snooze-button").click()
                expect(pending).to_have_text("2")
                page.get_by_role("tab", name="To Do").click()
                row.get_by_role("button",name="Mark as done").click()
                expect(pending).to_have_text("1")
                # CE defers removal while the pointer is over the list to allow Undo.
                done=page.get_by_role("tab",name="Done",exact=True)
                done.hover()
                expect(row).to_have_count(0)
                done.click()
                expect(row.get_by_role("button", name="Undo",exact=True)).to_be_visible()
                browser.close()
            item=call("reader",todos+"?state=done")[0]
            assert item["target_type"]=="MergeRequest" and item["target"]["id"]==mr["id"]
            call("reader",review_path+"/todo","POST",expected=201)
            assert len(call("reader",todos+"?type=MergeRequest&action=marked")) == 1
            assert call("reader",todos+"?project_id=999999")==[]
            assert call("reader",todos+"?per_page=1&page=2")[0]["id"]==task["id"]
            call("owner",member,"DELETE",expected=204)
            assert call("reader",todos)==[] and call("reader",todos+"?state=done")==[]
            assert graphql("reader",todo_counts)["currentUser"]["pending"]["count"]==0
            assert graphql("reader",review_counts)["mergeRequests"]["count"]==0
            ids={"ids":["gid://gitlab/Todo/"+str(task["id"])]}
            assert graphql("reader",resolve,ids)["todoResolveMany"]["todos"]==[]
            assert call("reader",dashboard+"issues")==[] and call("reader",dashboard+"merge-requests")==[]
            call("reader",todos+"/"+str(task["id"])+"/mark_as_done","POST",expected=404)
    print("PASS: personal issue/MR assignments, manual to-dos, pagination, duplicate races, revoked membership and Chromium navigation")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-personal-") as directory:
        exercise(Path(directory),os.environ.copy())
