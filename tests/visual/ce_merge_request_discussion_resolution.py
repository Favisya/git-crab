"""Compare resolving and reopening threads from the original CE Overview or Changes tab."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import time
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import NOTE_SCHEMA, fill_editor, merge_request_fixture, write_response
from ce_native_branch import ce_browser, test_instance
from ce_work_item_updates import PIN, SCHEMA_DIR
from fixture import api, git

ATTESTATION = 'x-forge-lab-merge-request-discussion'


def exercise(args, owner, peer):
    with merge_request_fixture(args, owner, peer) as (base, project_path, mr, _):
        mr_api = project_path + f"/merge_requests/{mr['iid']}"
        mr_url = base + '/' + args.project + f"/-/merge_requests/{mr['iid']}"
        owner_id, peer_id = (api(account, '/user')['id'] for account in (owner, peer))
        membership = api(owner, project_path + '/members', 'POST', {'user_id': peer_id, 'access_level': 20})
        assert membership['access_level'] == 20
        refs = None
        if args.diff:
            deadline = time.monotonic() + 25
            while not ((refs := api(owner, mr_api)['diff_refs']) and all(refs.values())):
                assert time.monotonic() < deadline, 'CE did not prepare the fixture diff'
                time.sleep(.25)

        def visit(page):
            assert page.goto(mr_url, wait_until='domcontentloaded').status == 200
            if args.diff:
                page.get_by_test_id('diffs-tab').click()
                page.wait_for_url(lambda url: urlsplit(url).path.endswith('/diffs'))

        def seed(browser, port):
            labels = uuid4().hex[:8]

            def start(body, line):
                fields = {'body': body + labels}
                if refs:
                    fields['position'] = refs | {'position_type': 'text', 'new_line': line,
                                                 'new_path': 'CONFIG.md', 'old_path': 'CONFIG.md'}
                return api(owner, mr_api + '/discussions', 'POST', fields)

            if args.file:
                context = ce_browser.browser_context(browser, base, 'desktop', port)
                try:
                    page = context.new_page()
                    ce_browser.sign_in(page, owner, base, True)
                    visit(page)
                    page.get_by_test_id('comment-files-button').click()
                    editor = page.get_by_test_id('file-discussions')
                    body = 'Review thread ' + labels
                    fill_editor(editor, 'reply-field', body)
                    with page.expect_response(write_response, timeout=30000) as submitted:
                        editor.get_by_test_id('reply-comment-button').click()
                    assert submitted.value.status == 200
                    started, = (row for row in api(owner, mr_api + '/discussions')
                                if row['notes'][0]['body'] == body)
                finally:
                    context.close()
            else:
                started = start('Review thread ', 1)
            thread_api = mr_api + f"/discussions/{started['id']}"
            reply = api(peer, thread_api + '/notes', 'POST', {'body': 'Reporter reply ' + labels})
            sibling = start('Independent thread ', 3)
            return started, reply, sibling

        def compare(browser, port, native, fixture):
            started, reply, sibling = fixture
            discussion_id = started['id']
            thread_api = mr_api + f'/discussions/{discussion_id}'
            sibling_api = mr_api + f"/discussions/{sibling['id']}"
            identifiers = [started['notes'][0]['id'], reply['id']]
            route_path = f'/discussions/{discussion_id}/resolve'
            target = mr_url + route_path
            original_positions = [row.get('position') for row in api(owner, thread_api)['notes']]
            sibling_before = api(owner, sibling_api)
            if args.diff:
                expected_type, expected_line = ('file', None) if args.file else ('text', 1)
                assert all(position and position['position_type'] == expected_type
                           and position['new_path'] == 'CONFIG.md' and position.get('new_line') == expected_line
                           and all(position[key] == value for key, value in refs.items())
                           for position in original_positions), original_positions

            def changed(response, method):
                return response.request.method == method and urlsplit(response.url).path.endswith(route_path)

            def send(page, method):
                with page.expect_response(lambda response: changed(response, method)) as result:
                    page.evaluate('''async ({ target, method }) => {
                        await fetch(target, {
                            method,
                            headers: {
                                'X-CSRF-Token': document.querySelector('meta[name="csrf-token"]').content,
                                'Accept': 'application/json',
                                'X-Requested-With': 'XMLHttpRequest',
                            },
                        });
                    }''', {'target': target, 'method': method})
                return result.value

            def live_state(resolved):
                record = api(owner, thread_api)
                assert record['resolved'] is resolved
                assert [note['id'] for note in record['notes']] == identifiers
                assert [note['author']['id'] for note in record['notes']] == [owner_id, peer_id]
                assert [note.get('position') for note in record['notes']] == original_positions
                for note in record['notes']:
                    assert note['resolvable'] and note['resolved'] is resolved
                    if resolved:
                        assert note['resolved_at'] and note['resolved_by']['id'] == owner_id
                    else:
                        assert note['resolved_at'] is None and note['resolved_by'] is None
                assert api(owner, sibling_api) == sibling_before
                return record['notes']

            def thread(page):
                return page.get_by_test_id('discussion-content').and_(
                    page.locator(f'[data-discussion-id="{discussion_id}"]'))

            def action(page, method, title, resolved):
                container = thread(page)
                button = container.get_by_role('button', name=title, exact=True).first
                expand = container.get_by_role('button', name='Expand replies', exact=True)
                expect(button.or_(expand).first).to_be_visible(timeout=30000)
                if not button.is_visible():
                    expand.click()
                expect(button).to_have_accessible_name(title)
                with page.expect_response(lambda response: changed(response, method)) as result:
                    button.click()
                response = result.value
                assert response.status == 200 and urlsplit(response.url).path == urlsplit(target).path
                assert (response.headers.get(ATTESTATION) == 'rust') == native, response.headers.get(ATTESTATION)
                body = response.json()
                assert body['id'] == discussion_id and body['resolved'] is resolved, (
                    body['id'], body['resolved'], discussion_id, resolved,
                )
                assert [note['id'] for note in body['notes']] == list(map(str, identifiers))
                if resolved:
                    assert body['resolved_by']['id'] == owner_id and body['resolved_at']
                assert page.reload(wait_until='domcontentloaded').status == 200
                if args.diff and resolved:
                    if args.file:
                        hidden = page.get_by_test_id('file-discussions').get_by_test_id('toggle-btn')
                    else:
                        line = page.get_by_role('row').filter(has_text='# Configuration').filter(
                            has=page.get_by_role('link', name='1', exact=True))
                        hidden = line.locator('xpath=following-sibling::*[1]').locator('[data-gutter-toggle] button')
                    expect(container.or_(hidden).first).to_be_visible(timeout=30000)
                    if not container.is_visible():
                        hidden.click()
                expect(container).to_be_visible(timeout=30000)
                if resolved:
                    expect(container).to_have_attribute('data-discussion-resolved', 'true')
                else:
                    expect(container).not_to_have_attribute('data-discussion-resolved', 'true')

            owner_context = ce_browser.browser_context(browser, base, 'desktop', port)
            peer_context = ce_browser.browser_context(browser, base, 'desktop', port)
            try:
                page, reporter = owner_context.new_page(), peer_context.new_page()
                ce_browser.sign_in(page, owner, base, True)
                ce_browser.sign_in(reporter, peer, base, True)
                for session in (page, reporter):
                    visit(session)
                expect(thread(reporter)).to_contain_text(started['notes'][0]['body'])
                expect(thread(reporter).get_by_role('button', name='Resolve thread', exact=True)).to_have_count(0)
                denied_resolve = send(reporter, 'POST')
                assert denied_resolve.status in (403, 404) and ATTESTATION not in denied_resolve.headers
                live_state(False)

                action(page, 'POST', 'Resolve thread', True)
                resolved = live_state(True)
                repeated = send(page, 'POST')
                assert repeated.status == 200 and ATTESTATION not in repeated.headers
                assert live_state(True) == resolved
                denied_reopen = send(reporter, 'DELETE')
                assert denied_reopen.status in (403, 404) and ATTESTATION not in denied_reopen.headers
                assert live_state(True) == resolved

                action(page, 'DELETE', 'Reopen thread', False)
                reopened = live_state(False)
                repeated = send(page, 'DELETE')
                assert repeated.status == 200 and ATTESTATION not in repeated.headers
                assert live_state(False) == reopened
                validator = Path(__file__).resolve().parents[1] / 'compat' / 'schemas.rb'
                checked = subprocess.run(
                    [os.environ.get('RUBY', 'ruby'), validator, args.upstream / SCHEMA_DIR],
                    input=json.dumps([
                        {'route': thread_api, 'schema': NOTE_SCHEMA, 'http': 200, 'body': notes}
                        for notes in (resolved, reopened)
                    ]),
                    capture_output=True, text=True, check=True,
                )
                resolved_schema, reopened_schema = json.loads(checked.stdout)
                expected_resolver_errors = {
                    f'value at `/{index}/resolved_by` is not one of the types: ["string", "null"]'
                    for index in range(2)
                }
                # The ordinary notes schema does not include the fields CE adds for a diff note.
                expected_position_errors = {
                    f'object property at `/{index}/{field}` is a disallowed additional property'
                    for index in range(2) for field in ('commit_id', 'position', 'suggestions')
                } if args.diff else set()
                assert set(resolved_schema['errors']) == expected_resolver_errors | expected_position_errors, (
                    resolved_schema['errors'])
                assert set(reopened_schema['errors']) == expected_position_errors, reopened_schema['errors']
                return denied_resolve.status, denied_reopen.status
            finally:
                peer_context.close()
                owner_context.close()

        with sync_playwright() as playwright:
            with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                with ce_browser.gateway(args.gateway, base, base) as (port, _):
                    stock = compare(browser, port, False, seed(browser, port))
                    fixture = seed(browser, port)
                note_id = fixture[0]['notes'][0]['id'] if args.diff else None
                with test_instance(args, merge_request_id=mr['id'], resolve_merge_request_discussions=True,
                                   diff_discussion_probe=note_id) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                        assert compare(browser, port, True, fixture) == stock
    return {
        ('original_changes_resolves_and_reopens_the_selected_diff_thread' if args.diff
         else 'original_overview_resolves_and_reopens_the_selected_thread'): True,
        'rest_and_reloaded_ui_agree_on_two_authors_and_resolver': True,
        'repeat_actions_keep_timestamps_and_sibling_thread_unchanged': True,
        'reporter_can_read_and_reply_but_cannot_resolve_or_reopen': True,
        ('both_modes_match_the_original_notes_schema_diagnostics_for_diff_fields' if args.diff
         else 'reopened_notes_pass_the_original_schema'): True,
        'both_resolved_responses_reproduce_the_stock_resolved_by_schema_mismatch': True,
        'both_writes_roll_back_to_postgresql_savepoints': True,
        'fixture_marked_for_deletion': True,
        **({'rest_diff_positions_unchanged': True} if args.diff else {}),
        **({'rest_file_positions_have_no_line_coordinates': True} if args.file else {}),
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    parser.add_argument('--diff', action='store_true', help='Use text line threads on the original Changes tab')
    parser.add_argument('--file', action='store_true', help='Use a thread on the entire file')
    options = parser.parse_args()
    if options.file:
        options.diff = True
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    git(options.upstream, 'diff', '--quiet', 'HEAD', '--', SCHEMA_DIR)
    print(json.dumps(exercise(options, json.loads(options.ce.read_text()),
                              json.loads(options.peer_ce.read_text())), indent=2))
