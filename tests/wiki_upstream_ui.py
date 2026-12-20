"""Exercise GitLab CE wiki browsing, editing and cloning against a real Git wiki."""

import json
import os
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright
import smoke
from work_item_session import password, sign_in


def write_markdown(form, body, selector="textarea:visible"):
    text = form.locator(selector).first
    switch = form.get_by_role("button", name="Switch to plain text editing")
    text.or_(switch).first.wait_for()
    if not text.is_visible():
        switch.click()
    text.fill(body)


def discussions(page, base, project, owner, outsider):
    def graphql(actor, query, variables=None, denied=False):
        status, content = smoke.api(
            base, "/api/graphql", "Bearer " + actor if actor else None, "POST",
            {"query": query, "variables": variables or {}},
        )
        result = json.loads(content)
        assert status == 200 and bool(result.get("errors")) == denied, (status, result)
        if denied:
            assert "permission" in result["errors"][0]["message"], result
        return result.get("data")

    query = """query Wiki($project:ProjectID!) {
      wikiPage(projectId:$project, slug:"home") {
        id
        awardEmoji { nodes { name } }
        userPermissions { markNoteAsInternal }
        discussions { nodes { id resolved notes { nodes { id body internal } } } }
      }
    }"""
    variables = {"project": f"gid://gitlab/Project/{project['id']}"}
    notes = page.get_by_test_id("wiki-note-content")
    form = page.get_by_test_id("wiki-note-comment-form")
    expect(form).to_be_visible()
    write_markdown(form, "Read **this** first")
    form.get_by_test_id("wiki-note-comment-button").click()
    expect(notes.locator("strong")).to_have_text("this")
    thumbs_up = page.locator('.wiki-comments [data-emoji-name="thumbsup"]')
    with page.expect_response(lambda response: "/api/graphql" in response.url and "awardEmojiToggle" in (
        response.request.post_data or ""
    )):
        thumbs_up.click()
    expect(thumbs_up.locator(".js-counter")).to_have_text("1")
    page.reload()
    expect(thumbs_up.locator(".js-counter")).to_have_text("1")
    expect(notes).to_have_text("Read this first")
    page.get_by_test_id("wiki-note-edit-button").click()
    edit = form.filter(has=page.get_by_test_id("wiki-note-save-button"))
    write_markdown(edit, "Edited public comment")
    edit.get_by_test_id("wiki-note-save-button").click()
    expect(notes).to_have_text("Edited public comment")
    page.get_by_test_id("wiki-note-reply-button").click()
    write_markdown(edit, "A reply")
    edit.get_by_test_id("wiki-note-save-button").click()
    expect(notes).to_have_count(2)
    expect(notes.filter(has_text="A reply")).to_be_visible()
    form.get_by_text("Make this an internal note").click()
    write_markdown(form, "Member-only note")
    form.get_by_test_id("wiki-note-comment-button").click()
    expect(notes.filter(has_text="Member-only note")).to_be_visible()
    saved = graphql(owner, query, variables)["wikiPage"]
    assert saved["awardEmoji"]["nodes"] == [{"name": "thumbsup"}], saved
    public, private = saved["discussions"]["nodes"]
    assert [n["body"] for n in public["notes"]["nodes"]] == ["Edited public comment", "A reply"]
    assert private["notes"]["nodes"][0]["internal"]
    for actor in (None, outsider):
        visible = graphql(actor, query, variables)["wikiPage"]
        assert not visible["userPermissions"]["markNoteAsInternal"]
        assert visible["discussions"]["nodes"] == [public], visible

    # A known internal discussion or note ID never confers access to it.
    graphql(outsider, """mutation ($input: CreateNoteInput!) {
        createNote(input:$input) { note { id } }
    }""", {"input": {"noteableId": saved["id"], "body": "Untrusted", "discussionId": private["id"]}}, denied=True)
    graphql(outsider, """mutation ($input: AwardEmojiToggleInput!) {
        awardEmojiToggle(input:$input) { toggledOn }
    }""", {"input": {"awardableId": private["notes"]["nodes"][0]["id"], "name": "heart"}}, denied=True)
    graphql(outsider, """mutation ($input: UpdateNoteInput!) {
        updateNote(input:$input) { note { id } }
    }""", {"input": {"id": public["notes"]["nodes"][0]["id"], "body": "Unauthorized edit"}}, denied=True)
    graphql(owner, """mutation ($id:DiscussionID!) {
        discussionToggleResolve(input:{id:$id, resolve:true}) { discussion { resolved } }
    }""", {"id": public["id"]})
    assert graphql(owner, query, variables)["wikiPage"]["discussions"]["nodes"][0]["resolved"]
    page.reload()
    private_note = page.get_by_test_id("wiki-note-parent").filter(has_text="Member-only note")
    private_note.get_by_role("button", name="More actions").click()
    private_note.get_by_test_id("wiki-note-delete-button").click()
    page.get_by_role("dialog").get_by_role("button", name="Delete comment", exact=True).click()
    expect(private_note).to_have_count(0)
    assert len(graphql(owner, query, variables)["wikiPage"]["discussions"]["nodes"]) == 1


def exercise(root, env):
    with smoke.cluster(root, env) as dsn:
        env = env | {"DATABASE_URL": dsn}
        owner_token = smoke.run(smoke.BINARY, "create-user", "editor", env=env).stdout.decode().strip()
        outsider_token = smoke.run(smoke.BINARY, "create-user", "outsider", env=env).stdout.decode().strip()
        owner_auth = smoke.auth("editor", owner_token)
        secret = password(env, "editor")
        with smoke.application(root, env) as base, sync_playwright() as playwright:
            status, content = smoke.api(
                base, "/api/v4/projects", owner_auth, "POST",
                {"name": "wiki-stock", "visibility": "public"},
            )
            assert status == 201, (status, content)
            project = json.loads(content)
            api = f"/api/v4/projects/{project['id']}/wikis"
            status, content = smoke.api(
                base, api, owner_auth, "POST", {"title": "home", "content": "A real wiki home."},
            )
            assert status == 201, (status, content)
            browser = playwright.chromium.launch(executable_path=env["CHROMIUM"])
            page = browser.new_page(viewport={"width": 1660, "height": 1050})
            expect.set_options(timeout=30000)
            failures = []
            page.on("pageerror", lambda error: failures.append(str(error)))
            wiki = project["web_url"] + "/-/wikis"
            page.goto(wiki)
            expect(page.get_by_test_id("wiki-page-content")).to_have_text("A real wiki home.")
            expect(page.locator(".js-wiki-page-header").get_by_text("Home", exact=True)).to_be_visible()
            expect(page.get_by_test_id("breadcrumb-links")).to_contain_text("Home")
            expect(page.get_by_test_id("wiki-edit-button")).to_have_count(0)
            page.get_by_test_id("view-all-pages-button").click()
            expect(page.locator(".wiki-page-details").get_by_test_id("wiki-page-link")).to_have_text("Home")
            page.locator(".wiki-page-details").get_by_test_id("wiki-page-link").click()
            menu = page.get_by_test_id("wiki-more-dropdown")
            menu.get_by_test_id("base-dropdown-toggle").click()
            expect(page.get_by_test_id("page-delete-button")).to_have_count(0)
            expect(page.get_by_test_id("page-new-button")).to_have_count(0)
            page.get_by_test_id("page-clone-button").click()
            clone = page.get_by_role("dialog")
            expect(clone.get_by_test_id("wiki-clone-modal-title")).to_be_visible()
            clone_url = project["http_url_to_repo"].removesuffix(".git") + ".wiki.git"
            assert f"git clone {clone_url}" in clone.locator("input").evaluate_all(
                "(inputs) => inputs.map(input => input.value)"
            )
            expect(clone.get_by_test_id("wiki-copy-http-url-button")).to_be_visible()
            smoke.git(env, "clone", clone_url, root / "wiki-clone", credentials=owner_auth)
            assert "A real wiki home." in next((root / "wiki-clone").glob("*.md")).read_text()

            sign_in(page, base, "editor", secret)
            page.goto(wiki)
            discussions(page, base, project, owner_token, outsider_token)
            page.get_by_test_id("wiki-more-dropdown").get_by_test_id("base-dropdown-toggle").click()
            page.get_by_test_id("page-new-button").click()
            title = page.get_by_test_id("wiki-title-textbox")
            expect(title).to_be_visible()
            expect(title).to_have_value("")
            title.fill("Quick start")
            wiki_form = page.locator(".wiki-form")
            write_markdown(wiki_form, "Getting started", "textarea#wiki_content:visible")
            page.get_by_test_id("wiki-submit-button").click()
            page.get_by_test_id("wiki-message-textbox").fill("Publish getting started")
            page.get_by_test_id("wiki-confirm-message").click()
            expect(page.get_by_test_id("wiki-page-content")).to_have_text("Getting started")
            status, content = smoke.api(base, api + "/Quick-start", owner_auth)
            assert status == 200 and "Getting started" in json.loads(content)["content"]
            page.goto(wiki + "/Quick-start/edit")
            expect(title).to_have_value("Quick start")
            write_markdown(wiki_form, "Updated instructions", "textarea#wiki_content:visible")
            page.get_by_test_id("wiki-submit-button").click()
            page.get_by_test_id("wiki-confirm-message").click()
            expect(page.get_by_test_id("wiki-page-content")).to_have_text("Updated instructions")
            assert "Updated instructions" in json.loads(smoke.api(base, api + "/Quick-start", owner_auth)[1])["content"]
            assert smoke.api(base, api + "/Quick-start", owner_auth, "DELETE")[0] == 204
            page.goto(wiki)
            page.get_by_test_id("wiki-more-dropdown").get_by_test_id("base-dropdown-toggle").click()
            page.get_by_test_id("page-delete-button").click()
            confirmation = page.get_by_role("dialog", name='Delete page "Home"?')
            expect(confirmation).to_be_visible()
            confirmation.get_by_test_id("confirm-deletion-button").click()
            expect(page.get_by_test_id("wiki-empty-state")).to_be_visible()
            assert smoke.api(base, api, owner_auth)[1] == b"[]"
            confluence = f"/api/v4/projects/{project['id']}/integrations/confluence"
            cloud = "https://docs.atlassian.net/wiki/spaces/project?view=all&start=0"
            assert smoke.api(base, confluence, owner_auth, "PUT", {"confluence_url": cloud})[0] == 200
            guest = browser.new_page()
            guest.on("pageerror", lambda error: failures.append(str(error)))
            guest.goto(wiki + "/-/confluence")
            expect(guest.locator("body")).to_have_attribute("data-page", "projects:confluences:show")
            empty = guest.get_by_test_id("wiki-empty-state")
            expect(empty.get_by_role("heading")).to_have_text("Confluence is enabled")
            expect(empty.get_by_test_id("empty-state-description")).to_contain_text("Confluence Workspace integration")
            expect(empty.get_by_role("link", name="Go to Confluence")).to_have_attribute("href", cloud)
            assert empty.locator("img").evaluate("(image) => image.naturalWidth > 0")
            assert smoke.api(base, confluence, owner_auth, "DELETE")[0] == 204
            assert guest.goto(wiki + "/-/confluence").status == 404
            assert not failures, failures
            browser.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="forge-wiki-ui-") as scratch:
        exercise(Path(scratch), os.environ.copy())
    print("PASS: upstream CE wiki browse, create, edit, threaded notes, reactions, real Git clone, authorization, deletion and Confluence")
