"""Compare ordinary Git history with the native CE commit list in Chromium."""

import argparse
import json
import os
from pathlib import Path
import re
import secrets
import tempfile
from urllib.error import HTTPError
from urllib.parse import quote, urlsplit
from urllib.request import Request, urlopen

from playwright.sync_api import expect, sync_playwright

import smoke
import work_item_session

BRANCH = "feature/docs"
FILE = "src/read me.txt"


def api(base, token, path, method="GET", data=None):
    request = Request(base + "/api/v4" + path, method=method,
                      headers={"PRIVATE-TOKEN": token, "Content-Type": "application/json"},
                      data=None if data is None else json.dumps(data).encode())
    try:
        with urlopen(request, timeout=20) as response:
            payload = response.read()
            return response.status, json.loads(payload) if payload else None
    except HTTPError as error:
        return error.code, None


def create_repository(root, env, base, actor, group_name, nested, cleanup):
    token = actor["token"]
    group = None
    scope = {"name": "history", "visibility": "private"}
    if nested:
        status, group = api(base, token, "/groups", "POST", {
            "name": group_name, "path": group_name, "visibility": "private",
        })
        assert status == 201, status
        cleanup.append(f"/groups/{group['id']}")
        status, subgroup = api(base, token, "/groups", "POST", {
            "name": "nested", "path": "nested", "parent_id": group["id"], "visibility": "private",
        })
        assert status == 201, status
        scope["namespace_id"] = subgroup["id"]
    status, project = api(base, token, "/projects", "POST", scope)
    assert status == 201, status
    if not nested:
        cleanup.append(f"/projects/{project['id']}")
    target = project["path_with_namespace"]
    clone = base + "/" + target + ".git"
    checkout = root / ("nested" if nested else "ordinary")
    checkout.mkdir()
    smoke.git(env, "init", "-b", "main", cwd=checkout)
    (checkout / "src").mkdir()
    for i in range(27):
        (checkout / "unrelated.txt").write_text(str(i))
        if i % 2 == 0:
            (checkout / FILE).write_text(str(i))
        smoke.git(env, "add", ".", cwd=checkout)
        date = f"2026-03-{i // 8 + 1:02}T12:{i % 8:02}:00Z"
        dated = env | {"GIT_AUTHOR_DATE": date, "GIT_COMMITTER_DATE": date}
        smoke.git(dated, "commit", "-m", f"History revision {i:02}", "-m", f"Details for revision {i:02}", cwd=checkout)
    smoke.git(env, "tag", "v1", cwd=checkout)
    smoke.git(env, "checkout", "-b", BRANCH, cwd=checkout)
    (checkout / FILE).write_text("Branch change")
    smoke.git(env, "add", ".", cwd=checkout)
    branch_date = "2026-03-05T13:10:00Z"
    dated = env | {"GIT_AUTHOR_DATE": branch_date, "GIT_COMMITTER_DATE": branch_date}
    smoke.git(dated, "commit", "-m", "Feature history", "-m", "Details on the slash branch", cwd=checkout)
    credential = smoke.auth(actor["username"], actor["token"])
    smoke.git(env, "push", clone, "main", BRANCH, "refs/tags/v1", credentials=credential, cwd=checkout)
    smoke.git(env, "ls-remote", clone, credentials=credential, cwd=checkout)
    return checkout, target


def login(page, base, actor):
    page.goto(base + "/users/sign_in")
    page.get_by_test_id("username-field").fill(actor["username"])
    page.get_by_test_id("password-field").fill(actor["password"])
    page.get_by_test_id("sign-in-button").click()
    page.wait_for_url(lambda url: urlsplit(url).path != "/users/sign_in")


def browser_session(browser, base, mobile, foreign):
    width, height = (390, 844) if mobile else (1440, 1000)
    session = browser.new_context(locale="en-US", timezone_id="UTC", reduced_motion="reduce",
                                  viewport={"width": width, "height": height}, is_mobile=mobile, has_touch=mobile)

    def only_local(route):
        address = route.request.url
        if address.startswith(base + "/"):
            route.continue_()
        else:
            destination = urlsplit(address)
            foreign.add((destination.scheme, destination.hostname))
            route.abort()

    session.route("**/*", only_local)
    return session


def capture(page, output, name):
    if output:
        output.mkdir(parents=True, exist_ok=True)
        page.evaluate("document.fonts.ready")
        page.screenshot(path=output / (name + ".png"))


def expected(env, checkout, branch, path=""):
    args = ["log", "--format=%H%x09%s", branch, "--"]
    if path:
        args.append(path)
    raw = smoke.git(env, *args, cwd=checkout).stdout.decode().splitlines()
    return [line.split("\t", 1) for line in raw]


def visible(page, items):
    rows = page.get_by_test_id("commit-row")
    expect(rows).to_have_count(len(items))
    if items:
        assert rows.first.get_by_text("History Author", exact=True).is_visible()
    links = page.get_by_test_id("commit-title-link")
    actual = links.evaluate_all("links => links.map(a => [new URL(a.href).pathname.split('/').pop(), a.textContent.trim()])")
    assert actual == items, (len(actual), len(items))
    return actual


def filter_commits(page, label, variable, value, items):
    root = page.get_by_test_id("filtered-search-input")
    root.locator("input:visible").last.click()
    root.get_by_test_id("filtered-search-suggestion").filter(has_text=re.compile(rf"^\s*{label}\s*$")).click()
    field = root.get_by_test_id("filtered-search-token-segment-input").first
    field.fill(value)

    def is_filtered_history(response):
        if not response.url.endswith("/api/graphql") or response.request.method != "POST":
            return False
        query = response.request.post_data_json
        return (
            isinstance(query, dict)
            and query.get("operationName") == "getCommitList"
            and query["variables"].get(variable) == value
        )

    with page.expect_response(is_filtered_history) as observed:
        field.press("Enter")
    result = observed.value.json()
    assert not result.get("errors"), result
    commits = result["data"]["project"]["repository"]["commits"]["nodes"]
    assert [[node["sha"], node["title"]] for node in commits] == items
    return visible(page, items)


def compare(browser, base, actor, env, checkout, project, label, output, foreign):
    url = base + "/" + project + "/-/commits/"
    full = expected(env, checkout, BRANCH)
    file = expected(env, checkout, BRANCH, FILE)
    report = {}
    for mobile in (False, True):
        device = "mobile" if mobile else "desktop"
        with browser_session(browser, base, mobile, foreign) as context:
            page = context.new_page()
            login(page, base, actor)
            assert page.goto(url + BRANCH + "?ref_type=heads").status == 200
            expect(page.get_by_test_id("page-heading")).to_have_text("Commits")
            expect(page.get_by_test_id("commits-ref-selector")).to_be_visible()
            first = visible(page, full[:20])
            report[device] = {"first": first, "dates": page.get_by_test_id("daily-commits-date").evaluate_all(
                "nodes => nodes.map(node => node.getAttribute('datetime'))")}
            capture(page, output, f"{label}-commits-{device}")
            row = page.get_by_test_id("commit-row").first
            row.press("Enter")
            expect(page.get_by_text("Details on the slash branch")).to_be_visible()
            if not mobile:
                details = row.get_by_test_id("commit-title-link")
                assert urlsplit(details.get_attribute("href")).path.endswith("/-/commit/" + full[0][0])
                browse = row.get_by_test_id("browse-files-button")
                assert urlsplit(browse.get_attribute("href")).path.endswith("/-/tree/" + full[0][0])
            pagination = page.get_by_test_id("commits-pagination")
            pagination.get_by_role("button", name=re.compile("next", re.I)).press("Enter")
            report[device]["next"] = visible(page, full[20:])
            pagination.get_by_role("button", name=re.compile("prev", re.I)).press("Enter")
            visible(page, full[:20])
            file_url = url + BRANCH + "/" + quote(FILE) + "?ref_type=heads"
            assert page.goto(file_url).status == 200
            report[device]["file"] = visible(page, file)
            capture(page, output, f"{label}-commits-file-{device}")
            assert page.get_by_test_id("daily-commits-list").first.evaluate("el => el.scrollWidth <= el.clientWidth + 1")
            if not mobile:
                directory = str(Path(FILE).parent)
                directory_url = url + BRANCH + "/" + quote(directory) + "?ref_type=heads"
                assert page.goto(directory_url).status == 200
                revisions = expected(env, checkout, BRANCH, directory)
                report[device]["directory"] = visible(page, revisions)
                browse = page.get_by_test_id("commit-row").first.get_by_test_id("browse-files-button")
                assert urlsplit(browse.get_attribute("href")).path.endswith(f"/-/blob/{revisions[0][0]}/{directory}")
                browse.click()
                page.wait_for_url(f"**/-/tree/{revisions[0][0]}/{directory}")

                revisions_by_message = [item for item in full if re.search(r"revision 0[0-5]$", item[1])]
                filters = [
                    ("message", "Message", "query", "REVISION 0[0-5]", revisions_by_message),
                    ("basic_pattern", "Message", "query", "History revision (00|01)", []),
                    ("author", "Author", "author", "HISTORY-AUTHOR@EXAMPLE.TEST", full[:20]),
                ]
                for key, name, variable, value, items in filters:
                    assert page.goto(url + BRANCH + "?ref_type=heads").status == 200
                    visible(page, full[:20])
                    report[device][key] = filter_commits(page, name, variable, value, items)
    return report


def exercise(root, env, base, actor, output, label, peer=None):
    group_name = "history-check-" + secrets.token_hex(4)
    env = env | {"GIT_AUTHOR_NAME": "History Author", "GIT_COMMITTER_NAME": "History Author",
                 "GIT_AUTHOR_EMAIL": "history-author@example.test", "GIT_COMMITTER_EMAIL": "history-author@example.test"}
    created = []
    cleanup = []
    try:
        for nested in (True, False):
            created.append(create_repository(root, env, base, actor, group_name, nested, cleanup))
        report = {}
        foreign = set()
        with sync_playwright() as driver:
            browser = driver.chromium.launch(executable_path=env.get("CHROMIUM"))
            checkout, project = created[0]
            report["nested"] = compare(browser, base, actor, env, checkout, project, label, output, foreign)
            with browser_session(browser, base, False, foreign) as session:
                page = session.new_page()
                login(page, base, actor)
                local_checkout, ordinary = created[1]
                ordinary_route = base + "/" + ordinary + "/-/commits"
                assert page.goto(ordinary_route).ok
                assert urlsplit(page.url).path.endswith("/-/commits/main")
                report["ordinary"] = visible(page, expected(env, local_checkout, "main")[:20])
            private = base + "/" + project + "/-/commits/" + BRANCH + "?ref_type=heads"
            with browser_session(browser, base, False, foreign) as visitor:
                page = visitor.new_page()
                page.goto(private)
                assert urlsplit(page.url).path == "/users/sign_in"
                if peer:
                    login(page, base, peer)
                    assert page.goto(private).status == 404
            browser.close()
        if label == "forge":
            assert not foreign, foreign
        return report
    finally:
        if label == "ce":
            for resource in reversed(cleanup):
                status, _ = api(base, actor["token"], resource, "DELETE")
                assert status in (200, 202, 204, 404), (resource.split("/")[1], status)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stock", type=Path, help="Credentials of the dedicated stock CE test account")
    parser.add_argument("--base", default="http://127.0.0.1:29841")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    env = os.environ.copy()
    with tempfile.TemporaryDirectory(prefix="forge-commit-history-") as temp:
        root = Path(temp)
        if args.stock:
            result = exercise(root, env, args.base.rstrip("/"), json.loads(args.stock.read_text()), args.output, "ce")
            label = "ce"
        else:
            with smoke.cluster(root, env) as dsn:
                env["DATABASE_URL"] = dsn
                accounts = []
                for name in ("owner", "peer"):
                    token = smoke.run(smoke.BINARY, "create-user", name, env=env).stdout.decode().strip()
                    accounts.append({"username": name, "token": token, "password": work_item_session.password(env, name)})
                with smoke.application(root, env) as base:
                    result = exercise(root, env, base, accounts[0], args.output, "forge", accounts[1])
            label = "forge"
    if args.output:
        args.output.mkdir(parents=True, exist_ok=True)
        (args.output / f"{label}-history.json").write_text(json.dumps(result, indent=2) + "\n")
        if label == "forge" and (stock := args.output / "ce-history.json").exists():
            assert result == json.loads(stock.read_text()), "Commit history differs from the stock Chromium result"
    print(f"PASS {label}: desktop/mobile private nested commits, slash branch, file and directory history, pagination, dates and ordinary Git")
