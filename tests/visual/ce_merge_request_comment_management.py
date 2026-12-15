"""Compare edits and deletes through the original CE Overview or Changes tab."""
import argparse
from contextlib import ExitStack
from hashlib import sha1
import json
import os
from pathlib import Path
import subprocess
import time
from urllib.error import HTTPError
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import NOTE_SCHEMA, fill_editor, merge_request_fixture, write_response
from ce_native_branch import ce_browser, test_instance
from ce_work_item_updates import PIN, SCHEMA_DIR
from fixture import api, git

EDIT_HEADER = 'x-forge-lab-merge-request-comment-update'
DELETE_HEADER = 'x-forge-lab-merge-request-comment-delete'


def note_response(response, method, note_id):
    path = urlsplit(response.url).path
    return (response.request.method == method
            and path.endswith((f'/notes/{note_id}', f'/notes/{note_id}.json')))


def request_as(page, note_id, target, method, payload=None):
    with page.expect_response(lambda result: note_response(result, method, note_id)) as sent:
        page.evaluate('''async ({ target, method, payload }) => {
            await fetch(target, {
                method,
                headers: {
                    'X-CSRF-Token': document.querySelector('meta[name="csrf-token"]').content,
                    'Content-Type': 'application/json',
                    'Accept': 'application/json, text/javascript, */*',
                    'X-Requested-With': 'XMLHttpRequest',
                },
                body: payload ? JSON.stringify(payload) : undefined,
            });
        }''', {'target': target, 'method': method, 'payload': payload})
    return sent.value


def exercise(args, author, peer):
    with merge_request_fixture(args, author, peer) as (base, project_path, mr, _):
        merge_api = project_path + f"/merge_requests/{mr['iid']}"
        notes = merge_api + '/notes'
        url = base + '/' + args.project + f"/-/merge_requests/{mr['iid']}"
        membership = api(author, project_path + '/members', 'POST', {
            'user_id': api(peer, '/user')['id'], 'access_level': 20,
        })
        assert membership['access_level'] == 20
        refs = None
        if args.diff:
            deadline = time.monotonic() + 25
            while not ((refs := api(author, merge_api)['diff_refs']) and all(refs.values())):
                assert time.monotonic() < deadline, 'CE did not prepare the fixture diff'
                time.sleep(.25)

        def visit(page):
            assert page.goto(url, wait_until='domcontentloaded').status == 200
            if args.diff:
                page.get_by_test_id('diffs-tab').click()
                page.wait_for_url('**/diffs')

        def compare(browser, port, native, reply_case):
            label = uuid4().hex[:8]
            original = f"Original **note {label}** by its author"
            markdown = f"Author's **edited Markdown {label}** — café"

            def start(body, line):
                fields = {'body': body}
                if args.diff:
                    fields['position'] = refs | {'position_type': 'text', 'new_line': line,
                                                 'new_path': 'CONFIG.md', 'old_path': 'CONFIG.md'}
                    if args.range and line == 3:
                        digest = sha1(b'CONFIG.md').hexdigest()
                        fields['position']['line_range'] = {
                            key: {'line_code': f'{digest}_0_{number}', 'type': 'new', 'new_line': number}
                            for key, number in (('start', 1), ('end', 3))
                        }
                return api(author, merge_api + '/discussions', 'POST', fields)

            def body_scope(page):
                if args.file:
                    return page.get_by_test_id('file-discussions')
                return page.get_by_test_id('rd-diff-file-body') if args.diff else page

            def visible_note(page, expected):
                container = body_scope(page)
                note = container.locator(f'#note_{target_id}')
                if parent:
                    discussion = container.get_by_test_id('discussion-content').filter(
                        has=page.locator(f"#note_{parent['id']}"))
                    expand = discussion.get_by_role('button', name='Expand replies', exact=True)
                    expect(note.or_(expand)).to_be_visible(timeout=30000)
                    if not note.is_visible():
                        expand.click()
                expect(note.locator('strong').filter(has_text=expected)).to_be_visible(timeout=30000)
                return note

            with ExitStack() as cleanup:
                context = ce_browser.browser_context(browser, base, 'desktop', port)
                cleanup.callback(context.close)
                page = context.new_page()
                ce_browser.sign_in(page, author, base, True)
                last_line = None if args.file else (3 if args.range else 1)
                parent = None
                sibling_body = 'Unchanged sibling ' + label
                sibling = (start(sibling_body, 1 if args.range else 3)['notes'][0] if args.diff
                           else api(author, notes, 'POST', {'body': sibling_body}))
                if not args.file:
                    if reply_case:
                        thread = start('Unchanged discussion parent ' + label, last_line)
                        parent = thread['notes'][0]
                        endpoint = merge_api + f"/discussions/{thread['id']}/notes"
                        seeded = api(author, endpoint, 'POST', {'body': original})
                    elif args.diff:
                        seeded = start(original, last_line)['notes'][0]
                    else:
                        seeded = api(author, notes, 'POST', {'body': original})
                visit(page)
                if args.file:
                    def post_file_note(scope, content):
                        fill_editor(scope, 'reply-field', content)
                        with page.expect_response(write_response, timeout=30000) as submitted:
                            scope.get_by_test_id('reply-comment-button').click()
                        assert submitted.value.status == 200
                        created, = (row for row in api(author, notes) if row['body'] == content)
                        return created

                    page.get_by_test_id('comment-files-button').click()
                    file_discussions = body_scope(page)
                    if reply_case:
                        parent = post_file_note(file_discussions, 'Unchanged discussion parent ' + label)
                        thread, = (row for row in api(author, merge_api + '/discussions')
                                   if row['notes'][0]['id'] == parent['id'])
                        discussion = file_discussions.get_by_test_id('discussion-content').filter(
                            has=page.locator(f"#note_{parent['id']}"))
                        discussion.get_by_role('textbox', name='Reply to comment', exact=True).click()
                        seeded = post_file_note(discussion, original)
                    else:
                        seeded = post_file_note(file_discussions, original)
                target_id, target_path = seeded['id'], notes + f"/{seeded['id']}"
                note = visible_note(page, 'note ' + label)
                note.get_by_test_id('note-edit-button').click()
                form = note if args.diff else note.locator('form.common-note-form')
                fill_editor(form, 'reply-field', markdown)
                with page.expect_response(lambda value: note_response(value, 'PUT', target_id)) as edited:
                    form.get_by_role('button', name='Save comment', exact=True).click()
                response = edited.value
                assert response.status == 200
                assert (response.headers.get(EDIT_HEADER) == 'rust') == native, response.headers.get(EDIT_HEADER)
                payload = response.json()
                if isinstance(payload.get('note'), dict):
                    payload = payload['note']
                assert payload['last_edited_by']['username'] == author['username']
                assert payload['last_edited_at']

                page.reload(wait_until='domcontentloaded')
                note = visible_note(page, 'edited Markdown ' + label)
                saved = api(author, target_path)
                assert saved['body'] == markdown and saved['author'] == seeded['author']
                assert saved['created_at'] == seeded['created_at'] and saved['updated_at'] >= seeded['updated_at']
                if args.diff:
                    assert saved['type'] == 'DiffNote' and saved['position'] == seeded['position']
                    assert saved['position'].get('new_line') == last_line and saved['position']['new_path'] == 'CONFIG.md'
                    if args.file:
                        assert saved['position']['position_type'] == 'file'
                        assert not saved['position'].get('line_range')
                    elif args.range:
                        span = saved['position']['line_range']
                        assert (span['start']['new_line'], span['end']['new_line']) == (1, last_line)
                if parent:
                    updated_discussion = api(author, merge_api + f"/discussions/{thread['id']}")
                    assert [entry['id'] for entry in updated_discussion['notes']] == [parent['id'], target_id]

                validator = Path(__file__).resolve().parents[1] / 'compat' / 'schemas.rb'
                validated = subprocess.run(
                    [os.environ.get('RUBY', 'ruby'), validator, args.upstream / SCHEMA_DIR],
                    input=json.dumps([{'route': target_path, 'schema': NOTE_SCHEMA, 'http': 200, 'body': [saved]}]),
                    capture_output=True, text=True, check=True,
                )
                expected = {
                    f'object property at `/0/{field}` is a disallowed additional property'
                    for field in ('commit_id', 'position', 'suggestions')
                } if args.diff else set()
                assert set(json.loads(validated.stdout)[0]['errors']) == expected, validated.stdout

                reporter_context = ce_browser.browser_context(browser, base, 'desktop', port)
                cleanup.callback(reporter_context.close)
                reporter = reporter_context.new_page()
                ce_browser.sign_in(reporter, peer, base, True)
                visit(reporter)
                read_only = visible_note(reporter, 'edited Markdown ' + label)
                expect(read_only.get_by_test_id('note-edit-button')).to_have_count(0)
                read_only.get_by_role('button', name='More actions').click()
                if args.diff:
                    expect(read_only.get_by_text('Delete comment', exact=True)).to_have_count(0)
                else:
                    expect(read_only.locator('.js-note-delete')).to_have_count(0)
                attempt = response.request.post_data_json
                attempt['note']['note'] = 'A reporter must not edit this note'
                denied = (
                    request_as(reporter, target_id, response.url, 'PUT', attempt),
                    request_as(reporter, target_id, response.url, 'DELETE'),
                )
                assert all(value.status in (403, 404) and EDIT_HEADER not in value.headers
                           and DELETE_HEADER not in value.headers for value in denied)
                assert api(author, target_path)['body'] == markdown

                note.get_by_role('button', name='More actions').click()
                if args.diff:
                    note.get_by_text('Delete comment', exact=True).click()
                else:
                    note.locator('.js-note-delete:visible').click()
                dialog = page.get_by_role('dialog')
                with page.expect_response(lambda value: note_response(value, 'DELETE', target_id)) as deleted:
                    dialog.get_by_role('button', name='Delete comment', exact=True).click()
                assert deleted.value.status == 200
                assert (deleted.value.headers.get(DELETE_HEADER) == 'rust') == native
                expect(note).to_have_count(0)
                page.reload(wait_until='domcontentloaded')
                sibling_scope = page.get_by_test_id('rd-diff-file-body') if args.file else body_scope(page)
                expect(sibling_scope.locator(f"#note_{sibling['id']}")).to_contain_text(sibling['body'])
                expect(note).to_have_count(0)
                try:
                    api(author, target_path)
                except HTTPError as error:
                    assert error.code == 404
                else:
                    raise AssertionError('deleted note was still readable through CE REST')
                assert api(author, notes + f"/{sibling['id']}")['body'] == sibling['body']
                if parent:
                    survivor = api(author, merge_api + f"/discussions/{thread['id']}")
                    assert [entry['id'] for entry in survivor['notes']] == [parent['id']]
                    assert survivor['notes'][0]['body'] == parent['body']
                return [value.status for value in denied]

        with sync_playwright() as playwright:
            with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                with ce_browser.gateway(args.gateway, base, base) as (port, _):
                    stock = [compare(browser, port, False, reply) for reply in (False, True)]
                with test_instance(args, merge_request_id=mr['id'], manage_merge_request_comments=not args.diff,
                                   manage_merge_request_diff_comments=args.diff) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                        assert [compare(browser, port, True, reply) for reply in (False, True)] == stock
    return {
        ('original_changes_forms_edit_and_delete_diff_notes_and_replies' if args.diff
         else 'original_overview_forms_edit_and_delete_existing_notes_and_replies'): True,
        ('markdown_editor_identity_diff_position_and_original_rest_schema_diagnostics_match' if args.diff
         else 'markdown_editor_identity_and_original_rest_schema_match'): True,
        'reporter_cannot_edit_or_delete_another_author_note': True,
        'rest_and_reload_confirm_deletion_and_leave_parent_and_sibling_intact': True,
        'update_and_delete_roll_back_with_the_postgresql_savepoint': True,
        'fixture_marked_for_deletion': True,
        **({'multi_line_range_preserved_in_original_rest_and_after_reload': True} if args.range else {}),
        **({'file_position_preserved_in_original_rest_and_after_reload': True} if args.file else {}),
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    parser.add_argument('--diff', action='store_true', help='Use original Changes forms and text-line notes')
    position = parser.add_mutually_exclusive_group()
    position.add_argument('--range', action='store_true', help='Seed a multiline text note on the Changes tab')
    position.add_argument('--file', action='store_true', help='Seed a note attached to the entire file')
    options = parser.parse_args()
    if (options.range or options.file) and not options.diff:
        parser.error('--range and --file require --diff')
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    git(options.upstream, 'diff', '--quiet', 'HEAD', '--', SCHEMA_DIR)
    print(json.dumps(exercise(options, json.loads(options.ce.read_text()),
                              json.loads(options.peer_ce.read_text())), indent=2))
