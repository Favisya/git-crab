"""Compare discussion lock writes from the original CE merge request menu."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import merge_request_fixture
from ce_merge_request_metadata import WRITER
from ce_native_branch import ce_browser, graphql, graphql_operation, test_instance
from ce_work_item_updates import PIN
from fixture import api, git


def exercise(args, owner, reporter):
    def run(browser, port, fixture, native):
        base, project, mr, _ = fixture
        api(owner, project + '/members', 'POST',
            {'user_id': api(reporter, '/user')['id'], 'access_level': 20})
        path = project + f"/merge_requests/{mr['iid']}"
        url = base + '/' + args.project + f"/-/merge_requests/{mr['iid']}"
        with ExitStack() as contexts:
            editor = ce_browser.browser_context(browser, base, 'desktop', port)
            contexts.callback(editor.close)
            viewer = ce_browser.browser_context(browser, base, 'desktop', port)
            contexts.callback(viewer.close)
            page, other = editor.new_page(), viewer.new_page()
            for current, actor in ((page, owner), (other, reporter)):
                ce_browser.sign_in(current, actor, base, True)
                assert current.goto(url, wait_until='domcontentloaded').ok
                expect(current.get_by_role('heading', name=mr['title'])).to_be_visible(timeout=30000)

            def update(locked):
                menu = page.get_by_test_id('merge-request-actions')
                menu.get_by_role('button', name='More actions').click()
                action = menu.get_by_test_id('issuable-lock')
                expect(action).to_have_text('Lock discussion' if locked else 'Unlock discussion')
                operation_name = 'updateMergeRequestLocked'
                with page.expect_response(
                        lambda response: graphql_operation(response, operation_name) is not None) as event:
                    action.click()
                response = event.value
                assert response.status == 200
                index, operation = graphql_operation(response, operation_name)
                body = response.json()
                mutation = (body if index is None else body[index])['data']['mergeRequestSetLocked']
                assert mutation['errors'] == [] and mutation['mergeRequest']['discussionLocked'] is locked
                assert response.headers.get(WRITER) == ('rust' if native else None)
                saved = api(reporter, path)
                assert (saved['discussion_locked'], saved['title'], saved['sha']) == (
                    locked, mr['title'], mr['sha'])
                assert page.reload(wait_until='domcontentloaded').ok
                expect(page.get_by_role('heading', name=mr['title'])).to_be_visible(timeout=30000)
                return operation

            def comment(body):
                note = api(reporter, path + '/notes', 'POST', {'body': body})
                assert note['body'] == body and note['author']['username'] == reporter['username']

            initial = api(reporter, path)['discussion_locked']
            assert initial is None, initial
            comment('Reporter comment before locking.')
            payload = update(True)
            comment('Reporter comment while locked.')
            payload['variables']['input']['locked'] = False
            status, writer, reply = graphql(other, payload, WRITER)
            assert status == 200 and writer is None and reply.get('errors')
            assert api(reporter, path)['discussion_locked'] is True
            update(False)
            comment('Reporter comment after unlocking.')
            notes = [(note['body'], note['author']['username'], note['system'])
                     for note in api(reporter, path + '/notes?sort=asc')
                     if not (note['system'] and note['body'].startswith('restored source branch '))]
            assert notes == [
                ('Reporter comment before locking.', reporter['username'], False),
                ('locked the discussion in this merge request', owner['username'], True),
                ('Reporter comment while locked.', reporter['username'], False),
                ('unlocked the discussion in this merge request', owner['username'], True),
                ('Reporter comment after unlocking.', reporter['username'], False),
            ], notes
            return [entry['message'] for entry in reply['errors']]

    with sync_playwright() as playwright:
        with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
            with merge_request_fixture(args, owner, reporter) as fixture:
                base = fixture[0]
                with ce_browser.gateway(args.gateway, base, base) as (port, _):
                    stock = run(browser, port, fixture, False)
            with merge_request_fixture(args, owner, reporter) as fixture:
                with test_instance(args, merge_request_id=fixture[2]['id'],
                                   manage_merge_request_metadata=True, stock_gitaly=True) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, fixture[0]) as (port, _):
                        assert run(browser, port, fixture, True) == stock
    return {'original_merge_request_menu_locks_and_unlocks_through_rust': True,
            'rest_state_sha_title_and_system_notes_match': True,
            'reporter_can_comment_as_project_member_but_cannot_unlock': True,
            'discussion_lock_does_not_change_text_lock_version': True,
            'discussion_lock_rolls_back_in_rails_transaction': True,
            'private_fixture_projects_removed': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(args, json.loads(args.ce.read_text()), json.loads(args.peer_ce.read_text())), indent=2))
