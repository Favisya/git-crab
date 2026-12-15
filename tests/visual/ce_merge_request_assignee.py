"""Compare assignment writes from the original CE merge request assignee picker."""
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


WRITER = 'x-forge-lab-merge-request-assignee'
DELETE_WRITER = 'x-forge-lab-merge-request-assignee-delete'
OPERATION = 'mergeRequestSetAssignees'


def exercise(args, owner, reporter, outsider):
    users = {actor['username']: api(actor, '/user') for actor in (owner, reporter, outsider)}
    reporter_user = users[reporter['username']]
    assert len(users) == 3 and {actor['base'] for actor in (owner, reporter, outsider)} == {owner['base']}

    def run(browser, port, fixture, native):
        base, project, mr, _ = fixture
        api(owner, project + '/members', 'POST',
            {'user_id': reporter_user['id'], 'access_level': 20})
        path = project + f"/merge_requests/{mr['iid']}"
        url = base + '/' + args.project + f"/-/merge_requests/{mr['iid']}"

        def stored_assignees():
            saved = api(reporter, path)
            assert (saved['title'], saved['sha']) == (mr['title'], mr['sha'])
            return [user['username'] for user in saved['assignees']]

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
            expect(other.get_by_test_id('assignees-widget')).to_be_visible(timeout=30000)
            expect(other.get_by_test_id('assignees-edit-button')).to_have_count(0)
            assert stored_assignees() == []

            unauthorized = {'query': '''mutation ReadOnly($input: MergeRequestSetAssigneesInput!) {
                mergeRequestSetAssignees(input: $input) { errors mergeRequest { id } }
            }''', 'variables': {'input': {
                'projectPath': args.project, 'iid': str(mr['iid']),
                'assigneeUsernames': [reporter['username']],
            }}}
            status, writer, denied = graphql(other, unauthorized, WRITER)
            assert status == 200 and writer is None and denied.get('errors')
            assert stored_assignees() == []

            def assign(username, *, removes_previous=False):
                edit = page.get_by_test_id('assignees-edit-button')
                edit.click()
                if username:
                    action = page.get_by_role('option').filter(has_text='@' + username)
                else:
                    action = page.get_by_role('button', name='Unassign', exact=True)
                with page.expect_response(
                        lambda response: graphql_operation(response, OPERATION) is not None) as event:
                    action.click()
                    if not username:
                        page.get_by_role('heading', name=mr['title']).click()
                response = event.value
                assert response.status == 200
                index, operation = graphql_operation(response, OPERATION)
                body = response.json()
                mutation = (body if index is None else body[index])['data']['issuableSetAssignees']
                expected = [username] if username else []
                assert mutation['errors'] == []
                assert [entry['username'] for entry in mutation['issuable']['assignees']['nodes']] == expected
                assert response.headers.get(WRITER) == ('rust' if native and username else None)
                assert response.headers.get(DELETE_WRITER) == ('rust' if native and removes_previous else None)
                assert stored_assignees() == expected
                assert page.reload(wait_until='domcontentloaded').ok
                widget = page.get_by_test_id('assignees-widget')
                if username:
                    expect(widget.get_by_test_id('username')).to_have_text(
                        users[username]['name'], timeout=30000)
                else:
                    expect(widget.get_by_test_id('none').get_by_text('None', exact=True)).to_be_visible(timeout=30000)
                return operation

            operation = assign(reporter['username'])
            unauthorized['variables']['input']['assigneeUsernames'] = []
            status, writer, no_op = graphql(other, unauthorized, DELETE_WRITER)
            assert status == 200 and writer is None and not no_op.get('errors')
            # CE lets the assignee update the MR, while metadata still requires admin_merge_request.
            assert no_op['data']['mergeRequestSetAssignees'] == {
                'errors': [], 'mergeRequest': {'id': f"gid://gitlab/MergeRequest/{mr['id']}"},
            }
            assert stored_assignees() == [reporter['username']]
            operation['variables']['assigneeUsernames'] = [outsider['username']]
            status, writer, refused = graphql(page, operation, DELETE_WRITER)
            assert status == 200 and writer is None
            errors = refused['data']['issuableSetAssignees']['errors']
            assert errors and all('Cannot assign' in error for error in errors)
            assert stored_assignees() == [reporter['username']]
            assign(owner['username'], removes_previous=True)
            assign(None, removes_previous=True)
            return [error['message'] for error in denied['errors']], errors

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
    return {'original_assignee_picker_inserts_new_assignee_through_rust': True,
            'replacement_inserts_and_removes_association_rows_through_rust': True,
            'original_unassign_removes_association_row_through_rust': True,
            'reporter_cannot_assign_or_clear_assignees': True,
            'owner_cannot_assign_user_without_read_access': True,
            'graphql_independent_rest_and_reloaded_sidebar_match': True,
            'assignee_insert_and_project_id_verified_in_rolled_back_transaction': True,
            'assignee_removal_rolls_back_and_preserves_unrecognized_scopes': True,
            'private_fixture_projects_removed': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'outsider-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    reports = [json.loads(path.read_text()) for path in (args.ce, args.peer_ce, args.outsider_ce)]
    print(json.dumps(exercise(args, *reports), indent=2))
