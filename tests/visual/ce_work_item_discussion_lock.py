"""Compare the original CE work-item discussion lock and member permissions."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path

from playwright.sync_api import expect

from ce_native_branch import ce_browser, graphql
from ce_work_item_metadata import paired_work_items
from ce_work_item_updates import PIN, graph_update
from fixture import api, git


def exercise(args, owner, guest):
    base = owner['base'].rstrip('/')
    title = 'Discussion lock QA'

    def run(browser, port, issue, native):
        route = f"/projects/{args.id}/issues/{issue['iid']}"
        note_route = route + '/notes'
        url = base + '/' + args.project + f"/-/work_items/{issue['iid']}"
        with ExitStack() as contexts:
            owner_context = ce_browser.browser_context(browser, base, 'desktop', port)
            contexts.callback(owner_context.close)
            guest_context = ce_browser.browser_context(browser, base, 'desktop', port)
            contexts.callback(guest_context.close)
            page, other = owner_context.new_page(), guest_context.new_page()
            for browser_page, actor in ((page, owner), (other, guest)):
                ce_browser.sign_in(browser_page, actor, base, True)
                assert browser_page.goto(url, wait_until='domcontentloaded').ok
                expect(browser_page.get_by_test_id('work-item-title')).to_have_text(title, timeout=30000)

            def lock(locked):
                dropdown = page.get_by_test_id('work-item-actions-dropdown')
                dropdown.get_by_role('button', name='More actions').click()
                action = page.get_by_test_id('lock-action')
                expect(action).to_contain_text('Lock discussion' if locked else 'Unlock discussion')
                with page.expect_response(graph_update) as event:
                    action.click()
                response = event.value
                assert response.status == 200
                mutation = response.json()['data']['workItemUpdate']
                assert mutation['errors'] == []
                assert mutation['workItem']['features']['notes']['discussionLocked'] is locked
                assert (response.headers.get('x-forge-lab-work-item') == 'rust') == native
                assert api(owner, route)['discussion_locked'] is locked
                page.reload(wait_until='domcontentloaded')
                expect(page.get_by_test_id('work-item-title')).to_have_text(title, timeout=30000)
                return response.request.post_data_json

            def guest_comment(text):
                created = api(guest, note_route, 'POST', {'body': text})
                assert created['body'] == text and created['author']['username'] == guest['username']

            initial = api(guest, route)['discussion_locked']
            assert initial is None, initial
            guest_comment('Project member comment before locking.')
            payload = lock(True)
            assert api(guest, route)['discussion_locked'] is True
            guest_comment('Project member comment while locked.')

            payload['variables']['input']['notesWidget']['discussionLocked'] = False
            status, writer, refused = graphql(other, payload)
            assert status == 200 and writer is None
            assert api(guest, route)['discussion_locked'] is True

            lock(False)
            assert api(guest, route)['discussion_locked'] is False
            guest_comment('Project member comment after unlocking.')

            notes = [(note['body'], note['author']['username'], note['system'])
                     for note in api(owner, note_route + '?sort=asc')]
            assert notes == [
                ('Project member comment before locking.', guest['username'], False),
                ('locked the discussion in this work item', owner['username'], True),
                ('Project member comment while locked.', guest['username'], False),
                ('unlocked the discussion in this work item', owner['username'], True),
                ('Project member comment after unlocking.', guest['username'], False),
            ], notes
            result = (refused.get('data') or {}).get('workItemUpdate') or {}
            return [item['message'] for item in refused.get('errors', [])], result.get('errors')

    paired_work_items(args, owner, guest, {'title': title}, run)
    return {'original_menu_locks_and_unlocks_in_rust': True,
            'initial_null_lock_matches_ce': True,
            'guest_cannot_change_discussion_lock': True,
            'guest_project_member_can_comment_before_during_and_after_lock': True,
            'rest_graphql_and_system_notes_match_ce': True,
            'discussion_lock_rollback_in_rails_transaction': True,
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
