"""Verify diff comment and reply writes from the original GitLab CE Changes tab."""
import argparse
import json
import os
from pathlib import Path
import time
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import fill_editor, merge_request_fixture, write_response
from ce_native_branch import ce_browser, test_instance
from ce_work_item_updates import PIN
from fixture import api, git

ATTESTATION = 'x-forge-lab-merge-request-diff-comment'


def exercise(args, owner, peer):
    with merge_request_fixture(args, owner, peer) as (base, project, mr, remove):
        mr_api = project + f"/merge_requests/{mr['iid']}"
        path = args.project + f"/-/merge_requests/{mr['iid']}"
        changes = base + '/' + path + '/diffs'
        deadline = time.monotonic() + 25
        while not ((refs := api(owner, mr_api)['diff_refs']) and all(refs.values())):
            assert time.monotonic() < deadline, 'CE did not prepare the fixture diff'
            time.sleep(.25)

        def compare(browser, port, native):
            label = uuid4().hex[:8]
            last_line = None if args.file else (3 if args.range else 1)
            subject = 'File' if args.file else 'Line'
            text = [f'{subject} **comment {label}**', f'{subject} **reply {label}**']
            contexts = [ce_browser.browser_context(browser, base, 'desktop', port) for _ in range(2)]
            try:
                page, outsider = [context.new_page() for context in contexts]
                ce_browser.sign_in(page, owner, base, True)
                assert page.goto(changes.removesuffix('/diffs'), wait_until='domcontentloaded').status == 200
                page.get_by_test_id('diffs-tab').click()
                page.wait_for_url('**/diffs')
                expect(page.get_by_test_id('file-tree-button').or_(
                    page.get_by_test_id('file-tree-drawer-button')).first).to_be_visible(timeout=30000)
                diff_body = page.get_by_test_id('file-discussions' if args.file else 'rd-diff-file-body')

                def submit(scope, body):
                    fill_editor(scope, 'reply-field', body)
                    button = scope.get_by_test_id('reply-comment-button')
                    with page.expect_response(write_response, timeout=30000) as submitted:
                        button.click()
                    response = submitted.value
                    assert response.status == 200, response.status
                    assert (response.headers.get(ATTESTATION) == 'rust') == native, response.headers.get(ATTESTATION)
                    rows = api(owner, mr_api + '/notes')
                    note, = (row for row in rows if row['body'] == body)
                    assert note['type'] == 'DiffNote' and note['author']['username'] == owner['username']
                    assert note['resolvable'] and not note['resolved'] and not note['system'] and not note['internal']
                    position = note['position']
                    assert all(position[key] == value for key, value in refs.items())
                    assert position['position_type'] == ('file' if args.file else 'text')
                    assert position.get('new_line') == last_line
                    assert position['new_path'] == 'CONFIG.md' and position['old_path'] == 'CONFIG.md'
                    assert position.get('old_line') is None
                    if args.file:
                        assert not position.get('line_range')
                    elif args.range:
                        span = position['line_range']
                        assert (span['start']['new_line'], span['end']['new_line']) == (1, last_line)
                    elif span := position.get('line_range'):
                        assert span['start'] == span['end']
                    strong = diff_body.locator(f"#note_{note['id']} strong").filter(has_text=body.split('**')[1])
                    expect(strong).to_be_visible()
                    return note, response

                if args.file:
                    toggle = page.get_by_test_id('comment-files-button')
                    expect(toggle).to_have_accessible_name('Comment on this file')
                    expect(toggle).to_be_enabled(timeout=30000)
                    toggle.press('Enter')
                else:
                    line = page.locator("a.rd-line-link[data-line-number='1']")
                    expect(line.first).to_be_visible(timeout=30000)
                    line.first.hover()
                    line.first.focus()
                    toggle = page.get_by_test_id('new_discussion_toggle')
                    expect(toggle).to_have_accessible_name('Add a comment to line 1')
                    toggle.click()
                if args.range:
                    diff_body.get_by_test_id('edit-line-range-button').click()
                    handle = page.locator('[data-line-range-handle="end"]')
                    expect(handle).to_be_focused()
                    handle.press('ArrowDown')
                    handle.press('ArrowDown')
                    handle.press('Enter')
                first, response = submit(diff_body, text[0])
                thread = diff_body.get_by_test_id('discussion-content').filter(
                    has=page.locator(f"#note_{first['id']}"))
                thread.get_by_role('textbox', name='Reply to comment', exact=True).click()
                reply, _ = submit(thread, text[1])
                assert first['position'] == reply['position']
                discussions = api(owner, mr_api + '/discussions')
                selected, = (entry for entry in discussions if entry['notes'][0]['id'] == first['id'])
                notes = selected['notes']
                assert [note['id'] for note in notes] == [first['id'], reply['id']]
                assert [note['body'] for note in notes] == text
                assert page.reload(wait_until='domcontentloaded').status == 200
                rendered_comment = diff_body.locator(f"#note_{first['id']} strong").filter(has_text=f'comment {label}')
                expect(rendered_comment).to_be_visible()
                rendered_reply = diff_body.locator(f"#note_{reply['id']} strong")
                expand = thread.get_by_role('button', name='Expand replies', exact=True)
                expect(rendered_reply.or_(expand).first).to_be_visible(timeout=30000)
                if not rendered_reply.is_visible():
                    expand.click()
                expect(rendered_reply).to_have_text(f'reply {label}')

                data = response.request.post_data_json

                def send(session, value):
                    data['note']['note'] = value
                    with session.expect_response(write_response) as submitted:
                        session.evaluate('''async ({ target, data }) => {
                            await fetch(target, {
                                method: 'POST',
                                headers: {
                                    'X-CSRF-Token': document.querySelector('meta[name="csrf-token"]').content,
                                    'Content-Type': 'application/json',
                                    'Accept': 'application/json',
                                },
                                body: JSON.stringify(data),
                            });
                        }''', {'target': response.url, 'data': data})
                    return submitted.value

                invalid = send(page, '')
                assert invalid.status == 422 and ATTESTATION not in invalid.headers
                ce_browser.sign_in(outsider, peer, base, True)
                assert outsider.goto(changes, wait_until='domcontentloaded').status == 404
                assert outsider.goto(base + '/-/user_settings/profile', wait_until='domcontentloaded').ok
                refused_body = 'An outsider cannot create diff comments ' + label
                denied = send(outsider, refused_body)
                assert denied.status in (403, 404) and ATTESTATION not in denied.headers
                assert not any(note['body'] == refused_body for note in api(owner, mr_api + '/notes'))
                remove(mr_api + f"/notes/{reply['id']}")
                remove(mr_api + f"/notes/{first['id']}")
                return first['position'], invalid.status, denied.status
            finally:
                for context in contexts:
                    context.close()

        with sync_playwright() as playwright:
            with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                with ce_browser.gateway(args.gateway, base, base) as (port, _):
                    stock = compare(browser, port, False)
                with test_instance(args, merge_request_id=mr['id'], create_merge_request_diff_comments=True) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                        assert compare(browser, port, True) == stock
    return {
        ('original_changes_creates_a_file_comment_and_reply' if args.file else
         'original_changes_keyboard_creates_a_text_range_comment_and_reply' if args.range else
         'original_changes_creates_a_text_line_comment_and_reply'): True,
        'both_diff_positions_and_markdown_match_after_reload': True,
        'rest_confirms_two_notes_in_the_same_open_thread': True,
        'invalid_comment_and_outside_member_refusals_match': True,
        'rust_diff_insert_rolls_back_with_outer_rails_transaction': True,
        'fixture_marked_for_deletion': True,
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    position = parser.add_mutually_exclusive_group()
    position.add_argument('--range', action='store_true', help='Select a range using the original keyboard controls')
    position.add_argument('--file', action='store_true', help='Comment on the entire file from its diff header')
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(args, json.loads(args.ce.read_text()), json.loads(args.peer_ce.read_text())), indent=2))
