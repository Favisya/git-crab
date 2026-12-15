"""Compare internal notes, replies and visibility from the original CE work-item page."""

import argparse
from contextlib import ExitStack
from copy import deepcopy
import json
import os
from pathlib import Path
import subprocess
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import merge_request_fixture
from ce_native_branch import ce_browser, test_instance
from ce_work_item_comments import ATTESTATION, NOTE_SCHEMA, note_mutation
from ce_work_item_updates import PIN, SCHEMA_DIR
from fixture import api, git


def exercise(args, owner, peer):
    with merge_request_fixture(args, owner, peer) as (base, project, _, remove):
        issue = api(owner, project + '/issues', 'POST', {'title': 'Internal notes QA'})
        note_path = project + f"/issues/{issue['iid']}/notes"
        url = f"{base}/{args.project}/-/work_items/{issue['iid']}"
        peer_id = api(peer, '/user')['id']
        membership = f'{project}/members/{peer_id}'

        def session(browser, port, identity, stack):
            context = ce_browser.browser_context(browser, base, 'desktop', port)
            stack.callback(context.close)
            page = context.new_page()
            ce_browser.sign_in(page, identity, base, True)
            assert page.goto(url, wait_until='domcontentloaded').ok
            return page

        def write(page, button, text, cleanup, native, mark=False):
            action = page.get_by_role('button', name=button, exact=True)
            form = page.locator('form.common-note-form').filter(has=action)
            editor = form.locator('textarea:visible')
            plain = form.get_by_role('button', name='Switch to plain text editing')
            expect(editor.or_(plain)).to_be_visible(timeout=30000)
            if not editor.is_visible():
                plain.click()
            editor.fill(text)
            if mark:
                checkbox = page.get_by_test_id('internal-note-checkbox')
                expect(checkbox).to_be_visible()
                form.get_by_text('Make this an internal note', exact=True).click()
                expect(checkbox).to_be_checked()
                action = page.get_by_role('button', name='Add internal note', exact=True)
            with page.expect_response(note_mutation, timeout=30000) as posted:
                action.click()
            response = posted.value
            result = response.json()['data']['createNote']
            assert response.status == 200 and not result['errors'] and result['note'], result
            note = result['note']
            note_id = int(note['id'].rsplit('/', 1)[-1])
            cleanup.callback(remove, f'{note_path}/{note_id}')
            assert (response.headers.get(ATTESTATION) == 'rust') == native
            if mark:
                assert response.request.post_data_json['variables']['input']['internal'] is True
            return note_id, note['discussion'], response

        def run(browser, port, native):
            label = uuid4().hex[:8]
            public = f'Normal **comment {label}**'
            internal = f'Private **note {label}**'
            reply = f'Private **reply {label}**'
            with ExitStack() as cleanup:
                first_page = session(browser, port, owner, cleanup)
                public_id, _, _ = write(first_page, 'Comment', public, cleanup, native)
                private_id, discussion, _ = write(first_page, 'Comment', internal, cleanup, native, mark=True)
                first_note = first_page.locator(f'#note_{private_id}')
                expect(first_note.get_by_test_id('internal-note-indicator')).to_be_visible()
                first_note.get_by_role('button', name='Reply to comment').click()
                reply_id, thread, response = write(first_page, 'Reply', reply, cleanup, native)
                assert thread['id'] == discussion['id']
                assert [row['body'] for row in thread['notes']['nodes']] == [internal, reply]

                assert first_page.reload(wait_until='domcontentloaded').ok
                expect(first_note.locator('strong')).to_have_text(f'note {label}')
                rendered_reply = first_page.locator(f'#note_{reply_id} strong')
                expand = first_page.get_by_role('button', name='Expand replies', exact=True)
                expect(rendered_reply.or_(expand)).to_be_visible(timeout=30000)
                if not rendered_reply.is_visible():
                    expand.click()
                expect(rendered_reply).to_have_text(f'reply {label}')

                batch = {row['id']: row for row in api(owner, note_path)}
                rows = [batch[x] for x in (public_id, private_id, reply_id)]
                assert [(row['body'], row['internal'], row['confidential']) for row in rows] == [
                    (public, False, False), (internal, True, True), (reply, True, True),
                ]
                verifier = Path(__file__).resolve().parents[1] / 'compat' / 'schemas.rb'
                checked = subprocess.run(
                    [os.environ.get('RUBY', 'ruby'), verifier, args.upstream / SCHEMA_DIR],
                    input=json.dumps([{'route': note_path, 'schema': NOTE_SCHEMA, 'http': 200, 'body': rows}]),
                    capture_output=True, text=True, check=True,
                )
                assert not json.loads(checked.stdout)[0]['errors'], checked.stdout

                api(owner, project + '/members', 'POST', {'user_id': peer_id, 'access_level': 10})
                cleanup.callback(remove, membership)
                guest = session(browser, port, peer, cleanup)
                expect(guest.locator(f'#note_{public_id}')).to_be_visible(timeout=30000)
                expect(guest.locator(f'#note_{private_id}')).to_have_count(0)
                expect(guest.locator(f'#note_{reply_id}')).to_have_count(0)
                expect(guest.get_by_test_id('internal-note-checkbox')).to_have_count(0)
                assert set(row['id'] for row in api(peer, note_path)) == {public_id}

                request = deepcopy(response.request.post_data_json)
                request['variables']['input']['body'] = 'Guest reply to an internal thread'
                with guest.expect_response(note_mutation) as posted:
                    guest.evaluate('''async (body) => {
                      await fetch('/api/graphql', {
                        method: 'POST',
                        headers: {'X-CSRF-Token': document.querySelector('meta[name="csrf-token"]').content,
                                  'Content-Type': 'application/json'},
                        body: JSON.stringify(body),
                      })
                    }''', request)
                denied = posted.value
                rejection = denied.json()['errors']
                assert denied.status == 200 and rejection and ATTESTATION not in denied.headers
                assert set(row['id'] for row in api(owner, note_path)) == {public_id, private_id, reply_id}

                api(owner, membership, 'PUT', {'access_level': 20})
                assert guest.reload(wait_until='domcontentloaded').ok
                expect(guest.locator(f'#note_{private_id}')).to_be_visible(timeout=30000)
                assert set(row['id'] for row in api(peer, note_path)) == {public_id, private_id, reply_id}
                return [entry['message'] for entry in rejection]

        with sync_playwright() as driver, driver.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
            with ce_browser.gateway(args.gateway, base, base) as (port, _):
                reference = run(browser, port, False)
            with test_instance(args, work_item_id=issue['id'], create_comments=True) as upstream:
                with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                    assert run(browser, port, True) == reference
    return {'internal_note_and_inherited_reply_written_in_rust': True,
            'guest_cannot_see_or_reply_and_reporter_can_read': True,
            'ordinary_comment_remains_visible_to_guest': True,
            'original_rest_schema_passes_and_internal_write_rolls_back': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    options = parser.parse_args()
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    subprocess.run(['git', '-C', options.upstream, 'diff', '--quiet', 'HEAD', '--', SCHEMA_DIR], check=True)
    print(json.dumps(exercise(options, json.loads(options.ce.read_text()),
                              json.loads(options.peer_ce.read_text())), indent=2))
