"""Shared fixture for the original CE work-item metadata controls."""
from contextlib import ExitStack
import os
from urllib.request import Request, urlopen

from playwright.sync_api import sync_playwright

from ce_native_branch import ce_browser, test_instance
from fixture import api


def paired_work_items(args, owner, guest, fields, run):
    base = owner['base'].rstrip('/')
    assert guest['base'].rstrip('/') == base and guest['username'] != owner['username']
    assert owner['username'] == args.owner and guest['username'] == args.peer
    scope = f'/projects/{args.id}'
    project = api(owner, scope)
    assert project['visibility'] == 'private' and project['path_with_namespace'] == args.project
    guest_id = api(guest, '/user')['id']

    def remove(path):
        request = Request(base + '/api/v4' + path, method='DELETE',
                          headers={'PRIVATE-TOKEN': owner['token']})
        with urlopen(request, timeout=20) as response:
            assert response.status == 204

    with ExitStack() as cleanup:
        api(owner, scope + '/members', 'POST', {'user_id': guest_id, 'access_level': 10})
        cleanup.callback(remove, scope + f'/members/{guest_id}')
        issues = []
        for _ in range(2):
            issue = api(owner, scope + '/issues', 'POST', fields)
            cleanup.callback(remove, scope + f"/issues/{issue['iid']}")
            issues.append(issue)
        with sync_playwright() as playwright:
            with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                with ce_browser.gateway(args.gateway, base, base) as (port, _):
                    stock = run(browser, port, issues[0], False)
                with test_instance(args, work_item_id=issues[1]['id'], stock_gitaly=True) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                        assert run(browser, port, issues[1], True) == stock
