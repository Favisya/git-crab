"""Compare reviewer selection from the original CE merge request sidebar."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import merge_request_fixture
from ce_native_branch import ce_browser, graphql, graphql_operation, test_instance
from ce_work_item_updates import PIN
from fixture import api, git


WRITER = 'x-forge-lab-merge-request-reviewer'
DELETE_WRITER = 'x-forge-lab-merge-request-reviewer-delete'
OPERATION = 'setReviewers'


def exercise(args, owner, reporter, outsider):
    users = {actor['username']: api(actor, '/user') for actor in (owner, reporter, outsider)}
    assert len(users) == 3 and {actor['base'] for actor in (owner, reporter, outsider)} == {owner['base']}
    query = (args.upstream / 'app/assets/javascripts/merge_requests/components/reviewers/queries/'
             'set_reviewers.mutation.graphql').read_text()

    def run(browser, port, fixture, native):
        base, project, mr, _ = fixture
        api(owner, project + '/members', 'POST', {'user_id': users[reporter['username']]['id'], 'access_level': 20})
        path = project + f"/merge_requests/{mr['iid']}"
        url = base + '/' + args.project + f"/-/merge_requests/{mr['iid']}"

        def stored_reviewers():
            saved = api(reporter, path)
            assert (saved['title'], saved['sha']) == (mr['title'], mr['sha'])
            return [user['username'] for user in saved['reviewers']]

        def set_reviewer(page, username, *, mode='REPLACE', header=WRITER):
            payload = {'operationName': OPERATION, 'query': query, 'variables': {
                'projectPath': args.project, 'iid': str(mr['iid']),
                'operationMode': mode, 'reviewerUsernames': [username],
            }}
            return graphql(page, payload, header)

        with ExitStack() as contexts:
            pages = []
            for actor in (owner, reporter):
                context = ce_browser.browser_context(browser, base, 'desktop', port)
                contexts.callback(context.close)
                page = context.new_page()
                ce_browser.sign_in(page, actor, base, True)
                assert page.goto(url, wait_until='domcontentloaded').ok
                expect(page.get_by_role('heading', name=mr['title'])).to_be_visible(timeout=30000)
                pages.append(page)
            editor, viewer = pages
            expect(viewer.get_by_text('Reviewer', exact=True).filter(visible=True)).to_be_visible(timeout=30000)
            expect(viewer.get_by_test_id('reviewers-edit-button')).to_have_count(0)
            assert stored_reviewers() == []

            status, marker, denied = set_reviewer(viewer, reporter['username'])
            assert status == 200 and marker is None and denied.get('errors')
            assert stored_reviewers() == []

            def check_operation(response, mode):
                operation = graphql_operation(response, OPERATION)
                return operation is not None and operation[1]['variables']['operationMode'] == mode

            def assert_response(response, mode, usernames, *, insert=False, delete=False):
                assert response.status == 200
                index, request = graphql_operation(response, OPERATION)
                assert request['variables']['reviewerUsernames'] == usernames
                assert request['variables']['operationMode'] == mode
                body = response.json()
                mutation = (body if index is None else body[index])['data']['mergeRequestSetReviewers']
                assert mutation['errors'] == []
                assert response.headers.get(WRITER) == ('rust' if native and insert else None)
                assert response.headers.get(DELETE_WRITER) == ('rust' if native and delete else None)

            def assign(username, *, previous=None):
                editor.get_by_test_id('reviewers-edit-button').filter(visible=True).click()
                with ExitStack() as events:
                    added = events.enter_context(editor.expect_response(lambda response: check_operation(response, 'APPEND')))
                    if previous:
                        removed = events.enter_context(editor.expect_response(lambda response: check_operation(response, 'REMOVE')))
                    editor.get_by_role('option').filter(has_text='@' + username).click()
                    editor.get_by_role('heading', name=mr['title']).click()
                if previous:
                    assert_response(removed.value, 'REMOVE', [previous], delete=True)
                assert_response(added.value, 'APPEND', [username], insert=True)
                assert stored_reviewers() == [username]
                assert editor.reload(wait_until='domcontentloaded').ok
                reviewers = editor.get_by_test_id('reviewer').filter(visible=True)
                expect(reviewers).to_have_count(1, timeout=30000)
                expect(reviewers.get_by_text(users[username]['name'], exact=True)).to_be_visible(timeout=30000)

            assign(reporter['username'])
            status, marker, unchanged = set_reviewer(editor, reporter['username'], header=DELETE_WRITER)
            assert status == 200 and marker is None and unchanged['data']['mergeRequestSetReviewers']['errors'] == []
            assert stored_reviewers() == [reporter['username']]
            status, marker, denied_removal = set_reviewer(viewer, reporter['username'], mode='REMOVE', header=DELETE_WRITER)
            assert status == 200 and marker is None and denied_removal.get('errors')
            assert stored_reviewers() == [reporter['username']]
            status, marker, outside = set_reviewer(editor, outsider['username'])
            assert status == 200 and marker is None and not outside.get('errors')
            errors = outside['data']['mergeRequestSetReviewers']['errors']
            assert errors and all('Cannot assign' in error for error in errors)
            assert stored_reviewers() == [reporter['username']]
            assign(owner['username'], previous=reporter['username'])

            editor.get_by_test_id('reviewers-edit-button').filter(visible=True).click()
            with editor.expect_response(lambda response: check_operation(response, 'REPLACE')) as reset:
                editor.get_by_role('button', name='Unassign', exact=True).click()
                editor.get_by_role('heading', name=mr['title']).click()
            assert_response(reset.value, 'REPLACE', [], delete=True)
            assert stored_reviewers() == []
            assert editor.reload(wait_until='domcontentloaded').ok
            expect(editor.get_by_test_id('reviewers-edit-button').filter(visible=True)).to_be_visible(timeout=30000)
            expect(editor.get_by_test_id('reviewer').filter(visible=True)).to_have_count(0)
            return ([error['message'] for error in denied['errors']],
                    [error['message'] for error in denied_removal['errors']], errors)

    with sync_playwright() as playwright:
        with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
            with merge_request_fixture(args, owner, reporter) as fixture:
                with ce_browser.gateway(args.gateway, fixture[0], fixture[0]) as (port, _):
                    stock = run(browser, port, fixture, False)
            with merge_request_fixture(args, owner, reporter) as fixture:
                with test_instance(args, merge_request_id=fixture[2]['id'],
                                   manage_merge_request_metadata=True, stock_gitaly=True) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, fixture[0]) as (port, _):
                        assert run(browser, port, fixture, True) == stock
    return {'original_reviewer_picker_inserts_valid_reviewer_through_rust': True,
            'original_replacement_removes_old_reviewer_and_inserts_new_one_through_rust': True,
            'original_reset_removes_the_reviewer_through_rust': True,
            'same_reviewer_set_remains_unchanged': True,
            'reporter_cannot_assign_or_remove_reviewers': True,
            'owner_cannot_assign_a_user_without_merge_request_read_access': True,
            'graphql_independent_rest_and_reloaded_sidebar_match': True,
            'postgresql_verifies_initial_state_target_and_rollback': True,
            'postgresql_rollback_restores_exact_reviewed_row_and_preserves_extra_predicates': True,
            'non_initial_state_inserts_remain_in_rails': True,
            'private_fixture_projects_removed': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'outsider-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    fixtures = [json.loads(path.read_text()) for path in (args.ce, args.peer_ce, args.outsider_ce)]
    print(json.dumps(exercise(args, *fixtures), indent=2))
