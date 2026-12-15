"""Compare ordinary review drafts in the unchanged CE merge request UI."""
import argparse
import json
import os
from pathlib import Path
import re
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import fill_editor, merge_request_fixture
from ce_native_branch import ce_browser, test_instance
from ce_work_item_updates import PIN
from fixture import api, git


def exercise(args, owner, peer):
    with merge_request_fixture(args, owner, peer) as (base, project, mr, _):
        api(owner, project + '/members', 'POST',
            {'user_id': api(peer, '/user')['id'], 'access_level': 20})
        route = f"/-/merge_requests/{mr['iid']}"
        url = base + '/' + args.project + route
        drafts = project + f"/merge_requests/{mr['iid']}/draft_notes"
        notes = project + f"/merge_requests/{mr['iid']}/notes"

        def run(browser, port, native):
            context = ce_browser.browser_context(browser, base, 'desktop', port)
            other = ce_browser.browser_context(browser, base, 'desktop', port)
            try:
                return review(context, other, native)
            finally:
                context.close()
                other.close()

        def review(context, other, native):
            page = context.new_page()
            ce_browser.sign_in(page, owner, base, True)
            assert page.goto(url, wait_until='domcontentloaded').ok
            form = page.get_by_test_id('comment-form')
            unique = uuid4().hex[:8]
            original = f'Owner draft {unique}'
            deleted = f'Discard draft {unique}'
            edited = f'Body **edited {unique}** in the review drawer'

            def write(action, method, suffix, button):
                pattern = re.compile(re.escape(route + '/drafts') + suffix + r'(?:\.json)?$')
                with page.expect_response(lambda response: response.request.method == method and
                                          pattern.search(urlsplit(response.url).path), timeout=30000) as result:
                    button.click()
                response = result.value
                assert response.ok, (action, response.status, response.text()[:500])
                header = response.headers.get('x-forge-lab-draft-' + action)
                assert (header == 'rust') == native, (action, header)
                return response

            fill_editor(form, 'comment-field', original)
            write('create', 'POST', '', form.get_by_test_id('start-review-button'))
            fill_editor(form, 'comment-field', deleted)
            write('create', 'POST', '', form.get_by_test_id('add-to-review-button'))
            rows = {row['note']: row['id'] for row in api(owner, drafts)}
            assert set(rows) == {original, deleted}
            assert api(peer, drafts) == []
            peer_page = other.new_page()
            ce_browser.sign_in(peer_page, peer, base, True)
            assert peer_page.goto(url, wait_until='domcontentloaded').ok
            expect(peer_page.get_by_test_id('comment-form')).to_be_visible(timeout=30000)
            expect(peer_page.get_by_text(original, exact=True)).to_have_count(0)
            refusal = peer_page.evaluate('''async (path) => {
                const response = await fetch(path, {
                    method: 'PUT',
                    headers: {
                        'X-CSRF-Token': document.querySelector('meta[name="csrf-token"]').content,
                        'Content-Type': 'application/json',
                        'Accept': 'application/json',
                    },
                    body: JSON.stringify({draft_note: {note: 'Another author cannot edit this draft'}}),
                });
                return {status: response.status, writer: response.headers.get('x-forge-lab-draft-update')};
            }''', urlsplit(url).path + f"/drafts/{rows[original]}")
            assert refusal['status'] in (403, 404) and refusal['writer'] is None, refusal
            assert {row['note']: row['id'] for row in api(owner, drafts)} == rows

            page.locator('button[data-testid="review-drawer-toggle"]').click()
            first = page.locator('.pending-review-item').filter(has_text=original)
            first.get_by_test_id('preview-item-edit').click()
            fill_editor(first, 'reply-field', edited)
            write('update', 'PUT', f"/{rows[original]}", first.get_by_role('button', name='Save comment'))
            expect(page.locator('.pending-review-item strong')).to_have_text(f'edited {unique}')
            discard = page.locator('.pending-review-item').filter(has_text=deleted)
            discard.get_by_test_id('preview-item-delete').click()
            dialog = page.get_by_role('dialog').filter(has_text='Are you sure you want to delete this pending comment?')
            write('delete', 'DELETE', f"/{rows[deleted]}", dialog.get_by_role('button', name='Delete comment'))
            assert [(row['id'], row['note']) for row in api(owner, drafts)] == [(rows[original], edited)]

            response = write('publish', 'POST', '/publish', page.get_by_test_id('submit-review-button'))
            assert isinstance(response.json()['review_id'], int)
            assert api(owner, drafts) == []
            published, = [row for row in api(peer, notes) if row['body'] == edited]
            assert published['author']['username'] == owner['username']
            assert not published['internal'] and not published['system']
            assert not any(row['body'] == deleted for row in api(peer, notes))
            assert peer_page.reload(wait_until='domcontentloaded').ok
            expect(peer_page.locator(f"#note_{published['id']} strong")).to_have_text(f'edited {unique}')
            return published['type'], response.status, refusal['status']

        with sync_playwright() as playwright:
            with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                with ce_browser.gateway(args.gateway, base, base) as (port, _):
                    stock = run(browser, port, False)
                with test_instance(args, merge_request_id=mr['id'], manage_merge_request_drafts=True) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                        assert run(browser, port, True) == stock
    return {'draft_create_update_delete_and_publish_match': True,
            'reporter_reads_published_note_only': True,
            'reporter_cannot_edit_another_authors_draft': stock[2],
            'outer_transaction_rolls_back_rust_writes': True,
            'fixture_marked_for_deletion': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    options = parser.parse_args()
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(options, json.loads(options.ce.read_text()),
                              json.loads(options.peer_ce.read_text())), indent=2))
