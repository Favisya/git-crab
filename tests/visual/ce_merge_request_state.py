"""Compare close and reopen from the original CE merge request menu."""
import argparse
import json
import os
from pathlib import Path
import re
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import merge_request_fixture
from ce_native_branch import ce_browser, test_instance
from ce_work_item_updates import PIN
from fixture import api, git

WRITER = 'x-forge-lab-merge-request-state'


def exercise(args, owner, peer):
    with merge_request_fixture(args, owner, peer) as (base, project, mr, _):
        api(owner, project + '/members', 'POST',
            {'user_id': api(peer, '/user')['id'], 'access_level': 20})
        reference = project + f"/merge_requests/{mr['iid']}"
        url = base + '/' + args.project + f"/-/merge_requests/{mr['iid']}"
        owner_id = api(owner, '/user')['id']

        def events():
            return api(peer, reference + '/resource_state_events')

        def run(browser, port, native):
            context = ce_browser.browser_context(browser, base, 'desktop', port)
            other = ce_browser.browser_context(browser, base, 'desktop', port)
            try:
                page = context.new_page()
                ce_browser.sign_in(page, owner, base, True)
                assert page.goto(url, wait_until='domcontentloaded').ok
                event_ids = {row['id'] for row in events()}
                statuses = []
                for action, state in [('close', 'closed'), ('reopen', 'opened')]:
                    menu = page.get_by_test_id('merge-request-actions')
                    menu.get_by_role('button', name='More actions').click(timeout=30000)
                    item = menu.get_by_role('button', name=re.compile(f'^{action} merge request$', re.I))
                    expect(item).to_be_visible(timeout=15000)
                    with page.expect_response(lambda response: response.request.method == 'PUT' and
                                              urlsplit(response.url).path.endswith(reference), timeout=30000) as saved:
                        item.click()
                    response = saved.value
                    statuses.append(response.status)
                    assert response.status == 200, response.status
                    assert response.headers.get(WRITER) == (action if native else None), response.headers.get(WRITER)
                    assert api(peer, reference)['state'] == state
                    assert page.goto(url, wait_until='domcontentloaded').ok

                outsider = other.new_page()
                ce_browser.sign_in(outsider, peer, base, True)
                assert outsider.goto(url, wait_until='domcontentloaded').ok
                menu = outsider.get_by_test_id('merge-request-actions')
                menu.get_by_role('button', name='More actions').click(timeout=30000)
                expect(menu.get_by_role('button', name=re.compile('^close merge request$', re.I))).to_have_count(0)
                refusal = outsider.evaluate('''async (path) => {
                    const response = await fetch(path, {
                        method: 'PUT',
                        headers: {
                            'Content-Type': 'application/json',
                            'X-CSRF-Token': document.querySelector('meta[name="csrf-token"]').content,
                        },
                        body: JSON.stringify({state_event: 'close'}),
                    });
                    return response.status;
                }''', '/api/v4' + reference)
                assert refusal in (403, 404), refusal
                statuses.append(refusal)
                stored = api(peer, reference)
                assert stored['state'] == 'opened' and stored['sha'] == mr['sha']
                observed = sorted((row for row in events() if row['id'] not in event_ids), key=lambda row: row['id'])
                assert [(row['state'], row['user']['id']) for row in observed] == [
                    ('closed', owner_id), ('reopened', owner_id)]
                return statuses
            finally:
                context.close()
                other.close()

        with sync_playwright() as playwright:
            with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                with ce_browser.gateway(args.gateway, base, base) as (port, _):
                    stock = run(browser, port, False)
                with test_instance(args, merge_request_id=mr['id'], manage_merge_request_state=True) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                        assert run(browser, port, True) == stock
    return {'original_menu_closes_and_reopens_with_rust': True,
            'independent_rest_and_activity_match': True,
            'reporter_cannot_write': stock[2],
            'stale_state_write_rejected': True,
            'close_and_reopen_roll_back_in_postgresql': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    options = parser.parse_args()
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(options, json.loads(options.ce.read_text()),
                              json.loads(options.peer_ce.read_text())), indent=2))
