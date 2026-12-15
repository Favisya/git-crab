"""Compare title and description writes from the original CE edit form."""
import argparse
from html import unescape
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

WRITER = 'x-forge-lab-merge-request-metadata'


def exercise(args, owner, peer):
    with merge_request_fixture(args, owner, peer) as (base, project, mr, _):
        api(owner, project + '/members', 'POST',
            {'user_id': api(peer, '/user')['id'], 'access_level': 20})
        reference = project + f"/merge_requests/{mr['iid']}"
        url = base + '/' + args.project + f"/-/merge_requests/{mr['iid']}"
        baseline = {'title': mr['title'], 'description': 'Baseline for the edit form'}
        path = urlsplit(url).path

        def run(browser, port, native):
            api(owner, reference, 'PUT', baseline)
            context = ce_browser.browser_context(browser, base, 'desktop', port)
            other = ce_browser.browser_context(browser, base, 'desktop', port)
            try:
                return edit(context, other, native)
            finally:
                context.close()
                other.close()

        def edit(context, other, native):
            page = context.new_page()
            ce_browser.sign_in(page, owner, base, True)
            assert page.goto(url + '/edit', wait_until='domcontentloaded').ok
            old_version = page.locator('[name="merge_request[lock_version]"]').input_value()
            unique = uuid4().hex[:8]
            title = f'Updated merge request {unique}'
            body = f'Ship the **reviewed changes {unique}**.'
            page.get_by_test_id('issuable-form-title-field').fill(title)
            wrapper = page.get_by_test_id('issuable-form-description-field')
            editor = page.locator('#merge_request_description:visible')
            switch = wrapper.get_by_role('button', name='Switch to plain text editing')
            expect(editor.or_(switch)).to_be_visible(timeout=30000)
            if not editor.is_visible():
                switch.click()
            editor.fill(body)
            button = page.get_by_role('button', name='Save changes')
            button.focus()
            with page.expect_response(lambda response: urlsplit(response.url).path == path and
                                      response.request.method in ('POST', 'PATCH', 'PUT'), timeout=30000) as saved:
                page.keyboard.press('Enter')
            response = saved.value
            assert response.status in (200, 302, 303), response.status
            assert response.headers.get(WRITER) == ('rust' if native else None), response.headers.get(WRITER)
            if not response.ok:
                page.wait_for_url(url, wait_until='domcontentloaded')
            assert page.goto(url, wait_until='domcontentloaded').ok
            expect(page.get_by_role('heading', name=title)).to_be_visible(timeout=30000)
            expect(page.locator('main strong').filter(has_text='reviewed changes ' + unique)).to_be_visible()

            def patch(session, title_value, version):
                return session.evaluate('''async ({ path, title, version, writer }) => {
                    const response = await fetch(path, {
                        method: 'PATCH',
                        headers: {
                            'Accept': 'application/json',
                            'Content-Type': 'application/json',
                            'X-CSRF-Token': document.querySelector('meta[name="csrf-token"]').content,
                        },
                        body: JSON.stringify({merge_request: {title, lock_version: version}}),
                    });
                    return {status: response.status, writer: response.headers.get(writer),
                            body: await response.text()};
                }''', {'path': path + '.json', 'title': title_value, 'version': version, 'writer': WRITER})

            conflict = patch(page, 'Stale edit', old_version)
            assert conflict['status'] == 409 and conflict['writer'] is None, conflict
            assert 'Someone edited this' in conflict['body']
            assert page.goto(url + '/edit', wait_until='domcontentloaded').ok
            new_version = page.locator('[name="merge_request[lock_version]"]').input_value()
            assert int(new_version) == int(old_version) + 1
            invalid = patch(page, '', new_version)
            assert invalid['status'] == 400 and invalid['writer'] is None, invalid

            outsider = other.new_page()
            ce_browser.sign_in(outsider, peer, base, True)
            assert outsider.goto(url, wait_until='domcontentloaded').ok
            refusal = patch(outsider, 'Reporter cannot edit the merge request', new_version)
            assert refusal['status'] in (403, 404) and refusal['writer'] is None, refusal
            current = api(peer, reference)
            assert current['title'] == title and current['description'] == body
            system_notes = (unescape(re.sub(r'<[^>]*>', '', row['body']))
                            for row in api(peer, reference + '/notes') if row['system'])
            assert any(title in note and 'changed title' in note for note in system_notes)

            assert page.goto(url, wait_until='domcontentloaded').ok
            menu = page.get_by_test_id('merge-request-actions')
            for label, next_title, draft in [
                ('Mark as draft', f'Draft: {title}', True), ('Mark as ready', title, False),
            ]:
                menu.get_by_role('button', name='More actions').click(timeout=30000)
                action = menu.get_by_role('button', name=label, exact=True)
                with page.expect_response(lambda response: urlsplit(response.url).path == path and
                                          response.request.method == 'PUT', timeout=30000) as toggled:
                    action.click()
                assert toggled.value.status == 200
                assert toggled.value.headers.get(WRITER) == ('rust' if native else None)
                expect(page.get_by_role('heading', name=next_title, exact=True)).to_be_visible(timeout=30000)
                assert page.reload(wait_until='domcontentloaded').ok
                expect(page.get_by_role('heading', name=next_title, exact=True)).to_be_visible(timeout=30000)
                stored = api(peer, reference)
                assert stored['draft'] is draft and stored['title'] == next_title and stored['sha'] == mr['sha']

            peer_menu = outsider.get_by_test_id('merge-request-actions')
            peer_menu.get_by_role('button', name='More actions').click(timeout=30000)
            expect(peer_menu.get_by_role('button', name='Mark as draft', exact=True)).to_have_count(0)
            denied_draft = outsider.evaluate('''async (path) => {
                const response = await fetch(path + '?merge_request%5Bwip_event%5D=draft&format=json', {
                    method: 'PUT',
                    headers: {
                        'X-CSRF-Token': document.querySelector('meta[name="csrf-token"]').content,
                        'Accept': 'application/json',
                    },
                });
                return {status: response.status, writer: response.headers.get('x-forge-lab-merge-request-metadata')};
            }''', path)
            assert denied_draft['status'] in (403, 404) and denied_draft['writer'] is None, denied_draft
            assert api(peer, reference)['draft'] is False
            return (response.status, conflict['status'], json.loads(conflict['body']), invalid['status'],
                    refusal['status'], denied_draft['status'])

        with sync_playwright() as playwright:
            with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                with ce_browser.gateway(args.gateway, base, base) as (port, _):
                    stock = run(browser, port, False)
                with test_instance(args, merge_request_id=mr['id'], manage_merge_request_metadata=True) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                        assert run(browser, port, True) == stock
    return {'original_edit_form_writes_title_and_markdown_with_rust': True,
            'independent_rest_and_system_note_match': True,
            'stale_conflict_leaves_newer_edit_intact': stock[1],
            'blank_title_is_invalid': stock[3], 'reporter_cannot_write': stock[4],
            'original_menu_writes_and_clears_draft_status': True,
            'reporter_cannot_set_draft_status': stock[5],
            'draft_flag_and_title_roll_back_together': True,
            'rust_write_rolls_back_in_ce_transaction': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    options = parser.parse_args()
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(options, json.loads(options.ce.read_text()),
                              json.loads(options.peer_ce.read_text())), indent=2))
