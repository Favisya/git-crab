"""Compare status writes in the original GitLab CE user menu."""
import argparse
from datetime import UTC, datetime
import json
import os
from pathlib import Path
import re
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import merge_request_fixture
from ce_native_branch import ce_browser, test_instance
from ce_work_item_updates import PIN
from fixture import api, git

STATUS = '/api/v4/user/status'
WRITER = 'x-forge-lab-profile-status'


def exercise(args, owner, peer):
    owner_id = api(owner, '/user')['id']

    def cleared(config):
        assert api(config, '/user/status') == {
            'emoji': None, 'message': None, 'availability': None,
            'message_html': '', 'clear_status_at': None,
        }

    def run(browser, port, native, base):
        context = ce_browser.browser_context(browser, base, 'desktop', port)
        peer_context = ce_browser.browser_context(browser, base, 'desktop', port)
        try:
            return edit(context, peer_context, native, base)
        finally:
            context.close()
            peer_context.close()
            api(owner, '/user/status', 'PUT', {})
            api(peer, '/user/status', 'PUT', {})

    def edit(context, peer_context, native, base):
        page = context.new_page()
        ce_browser.sign_in(page, owner, base, True)
        assert page.goto(base + '/-/user_settings/profile', wait_until='domcontentloaded').ok
        unique = uuid4().hex[:8]

        def modal():
            page.get_by_test_id('user-menu-toggle').click()
            page.get_by_test_id('status-item').click()
            dialog = page.get_by_role('dialog', name='Set a status')
            expect(dialog).to_be_visible(timeout=30000)
            return dialog

        def submit(dialog, action, label='Set status'):
            with page.expect_response(lambda response: response.request.method == 'PATCH' and
                                      urlsplit(response.url).path == STATUS, timeout=30000) as result:
                dialog.get_by_role('button', name=label, exact=True).click()
            response = result.value
            assert response.ok, (action, response.status)
            assert response.headers.get(WRITER) == (action if native else None), (action, response.headers.get(WRITER))
            expect(dialog).not_to_be_visible(timeout=30000)
            return response.status

        dialog = modal()
        dialog.get_by_role('textbox', name='Status message').fill(f'Busy :coffee: {unique}')
        busy = dialog.get_by_role('checkbox', name='Set yourself as busy')
        busy.press('Space')
        expect(busy).to_be_checked()
        dialog.locator('#clear-status-after-value-listbox').click()
        dialog.get_by_role('option', name=re.compile('30 min', re.I)).click()
        created = submit(dialog, 'insert')
        prior = api(peer, f'/users/{owner_id}/status')
        assert prior['emoji'] == 'speech_balloon' and prior['message'] == f'Busy :coffee: {unique}'
        assert prior['availability'] == 'busy' and 'coffee' in prior['message_html']
        deadline = datetime.fromisoformat(prior['clear_status_at'])
        assert 28 * 60 < (deadline - datetime.now(UTC)).total_seconds() < 31 * 60

        dialog = modal()
        expect(dialog.get_by_role('textbox', name='Status message')).to_have_value(prior['message'])
        dialog.get_by_role('textbox', name='Status message').fill(f'Available {unique}')
        busy.press('Space')
        expect(busy).not_to_be_checked()
        updated = submit(dialog, 'update')
        changed = api(owner, '/user/status')
        assert changed['message'] == f'Available {unique}' and changed['availability'] == 'not_set'
        assert changed['clear_status_at'] == prior['clear_status_at']

        def patch(session, data):
            return session.evaluate('''async ({ path, data, writer }) => {
                const response = await fetch(path, {
                    method: 'PATCH',
                    headers: {
                        'Accept': 'application/json',
                        'Content-Type': 'application/json',
                        'X-CSRF-Token': document.querySelector('meta[name="csrf-token"]').content,
                    },
                    body: JSON.stringify(data),
                });
                return [response.status, response.headers.get(writer)];
            }''', {'path': STATUS, 'data': data, 'writer': WRITER})

        invalid = patch(page, {'message': 'x' * 101})
        assert invalid[0] in (400, 422) and invalid[1] is None, invalid
        assert api(owner, '/user/status') == changed

        other = peer_context.new_page()
        ce_browser.sign_in(other, peer, base, True)
        assert other.goto(base + '/-/user_settings/profile', wait_until='domcontentloaded').ok
        assert patch(other, {'user_id': owner_id, 'message': f'Only the peer {unique}'}) == [200, None]
        assert api(peer, '/user/status')['message'] == f'Only the peer {unique}'
        assert api(owner, '/user/status') == changed

        removed = submit(modal(), 'delete', 'Remove status')
        cleared(owner)
        return created, updated, invalid[0], removed

    cleared(owner)
    cleared(peer)
    with merge_request_fixture(args, owner, peer) as (base, _, _, _):
        with sync_playwright() as playwright:
            with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                with ce_browser.gateway(args.gateway, base, base) as (port, _):
                    stock = run(browser, port, False, base)
                with test_instance(args, profile_status_id=owner_id) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                        assert run(browser, port, True, base) == stock
    return {'stock_menu_create_update_and_clear_route_through_rust': True,
            'busy_emoji_and_clear_time_read_through_rest': True,
            'peer_cannot_change_another_users_status': True,
            'overlong_status_refused': stock[2],
            'status_mutations_rollback_in_ce_transactions': True,
            'two_disposable_accounts_restored': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'status-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    options = parser.parse_args()
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(options, json.loads(options.ce.read_text()),
                              json.loads(options.peer_ce.read_text())), indent=2))
