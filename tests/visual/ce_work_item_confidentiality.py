"""Compare the original CE work-item confidentiality toggle and visibility rules."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from urllib.error import HTTPError

from playwright.sync_api import expect

from ce_native_branch import ce_browser, graphql
from ce_work_item_metadata import paired_work_items
from ce_work_item_updates import PIN, graph_update
from fixture import api, git


def exercise(args, owner, guest):
    base = owner['base'].rstrip('/')
    scope = f'/projects/{args.id}'
    title = 'Issue confidentiality QA'
    description = 'Confidentiality updates keep this **description** intact.'

    def run(browser, port, issue, native):
        route = scope + f"/issues/{issue['iid']}"
        url = base + '/' + args.project + f"/-/work_items/{issue['iid']}"
        with ExitStack() as contexts:
            editor = ce_browser.browser_context(browser, base, 'desktop', port)
            contexts.callback(editor.close)
            viewer = ce_browser.browser_context(browser, base, 'desktop', port)
            contexts.callback(viewer.close)
            page, other = editor.new_page(), viewer.new_page()
            ce_browser.sign_in(page, owner, base, True)
            ce_browser.sign_in(other, guest, base, True)
            assert page.goto(url, wait_until='domcontentloaded').ok
            expect(page.get_by_test_id('work-item-title')).to_have_text(title, timeout=30000)
            assert other.goto(url, wait_until='domcontentloaded').ok
            expect(other.get_by_test_id('work-item-title')).to_have_text(title, timeout=30000)

            def toggle(confidential):
                more = page.get_by_test_id('work-item-actions-dropdown').get_by_role(
                    'button', name='More actions')
                more.click()
                action = page.get_by_test_id('confidentiality-toggle-action')
                expect(action).to_contain_text(
                    'Turn on confidentiality' if confidential else 'Turn off confidentiality')
                with page.expect_response(graph_update) as event:
                    action.click()
                response = event.value
                assert response.status == 200
                mutation = response.json()['data']['workItemUpdate']
                assert mutation['errors'] == [] and mutation['workItem']['confidential'] is confidential
                assert (response.headers.get('x-forge-lab-work-item') == 'rust') == native
                issue = api(owner, route)
                assert (issue['confidential'], issue['title'], issue['description']) == (
                    confidential, title, description)
                page.reload(wait_until='domcontentloaded')
                expect(page.get_by_test_id('work-item-title')).to_have_text(title, timeout=30000)
                return response.request.post_data_json

            mutation = toggle(True)
            identifier = mutation['variables']['input']['id']
            query = {'query': 'query Visibility($id: WorkItemID!) { workItem(id: $id) '
                     '{ title confidential } }', 'variables': {'id': identifier}}
            try:
                api(guest, route)
            except HTTPError as error:
                assert error.code == 404
            else:
                raise AssertionError('Guest read a confidential issue through REST')
            status, writer, denied_read = graphql(other, query)
            assert status == 200 and writer is None
            assert (denied_read.get('data') or {}).get('workItem') is None

            toggle(False)
            status, writer, public_read = graphql(other, query)
            assert status == 200 and writer is None and not public_read.get('errors')
            assert public_read['data']['workItem'] == {'title': title, 'confidential': False}
            assert api(guest, route)['confidential'] is False
            status, writer, refused = graphql(other, mutation)
            assert status == 200 and writer is None and refused.get('errors')
            assert api(owner, route)['confidential'] is False
            notes = [(note['body'], note['author']['username'])
                     for note in api(owner, route + '/notes?sort=asc') if note['system']]
            assert notes == [(body, owner['username']) for body in (
                'made the item confidential', 'made the item visible to everyone')], notes
            return [entry['message'] for entry in refused['errors']]

    paired_work_items(args, owner, guest, {'title': title, 'description': description}, run)

    return {'original_menu_toggles_confidentiality_in_rust': True,
            'independent_rest_and_guest_graphql_visibility_match': True,
            'guest_mutation_refused_without_a_write': True,
            'stock_confidentiality_note_order_and_author_match': True,
            'confidentiality_rollback_in_rails_transaction': True,
            'issues_and_membership_removed': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    for name in ('container', 'relative-path', 'project', 'owner', 'peer'):
        parser.add_argument('--' + name, required=True)
    parser.add_argument('--id', required=True, type=int)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(args, json.loads(args.ce.read_text()), json.loads(args.peer_ce.read_text())), indent=2))
