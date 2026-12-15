"""Compare inherited group labels in the original CE merge request sidebar."""
import argparse
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
from urllib.request import Request, urlopen
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import merge_request_fixture
from ce_merge_request_project_label import DELETE_WRITER, WRITER, assert_label_change, choose_labels, remove_label
from ce_native_branch import ce_browser, graphql, test_instance
from ce_work_item_updates import PIN
from fixture import api, git


@contextmanager
def grouped_merge_request(args, owner, reporter):
    name = 'mr-all-ancestor-label-qa-' + uuid4().hex[:10]
    top = api(owner, '/groups', 'POST', {'name': name, 'path': name, 'visibility': 'private'})
    root_path = f"/groups/{top['id']}"
    try:
        upper = api(owner, '/groups', 'POST',
                    {'name': 'project-upper', 'path': 'project-upper', 'parent_id': top['id'], 'visibility': 'private'})
        parent, sibling = [
            api(owner, '/groups', 'POST',
                {'name': path, 'path': path, 'parent_id': upper['id'], 'visibility': 'private'})
            for path in ('project-parent', 'project-sibling')
        ]
        data = [(parent, 'Parent group label', '#aa4465'),
                (upper, 'Grandparent group label', '#476ca0'),
                (top, 'Farther ancestor label', '#4f437d'),
                (sibling, 'Unrelated sibling label', '#27844a')]
        labels = [api(owner, f"/groups/{group['id']}/labels", 'POST', {'name': name, 'color': color})
                  for group, name, color in data]
        reporter_id = api(reporter, '/user')['id']
        api(owner, root_path + '/members', 'POST', {'user_id': reporter_id, 'access_level': 20})
        with merge_request_fixture(args, owner, reporter, namespace_id=parent['id']) as fixture:
            _, project, mr, _ = fixture
            assert args.project.startswith(parent['full_path'] + '/')
            labels.append(api(owner, project + '/labels', 'POST',
                              {'name': 'Local project label', 'color': '#326783'}))
            path = project + f"/merge_requests/{mr['iid']}"
            assigned = api(owner, path, 'PUT', {'assignee_ids': [reporter_id]})
            assert [user['id'] for user in assigned['assignees']] == [reporter_id]
            yield fixture, labels
    finally:
        request = Request(owner['base'].rstrip('/') + '/api/v4' + root_path, method='DELETE',
                          headers={'PRIVATE-TOKEN': owner['token']})
        with urlopen(request, timeout=30) as response:
            assert response.status == 202


def exercise(args, owner, reporter):
    def run(browser, port, fixture, labels, native):
        base, project, mr, _ = fixture
        path = project + f"/merge_requests/{mr['iid']}"
        url = base + '/' + args.project + f"/-/merge_requests/{mr['iid']}"
        parent, grandparent, ancestor, sibling, local = labels
        parent_name, grandparent_name, ancestor_name = (label['name'] for label in labels[:3])
        parent_state = {parent_name: parent['color']}
        grandparent_state = {grandparent_name: grandparent['color']}
        ancestor_state = {ancestor_name: ancestor['color']}
        local_state = {local['name']: local['color']}

        def stored_labels():
            saved = api(reporter, path)
            assert (saved['title'], saved['sha']) == (mr['title'], mr['sha'])
            assert [user['username'] for user in saved['assignees']] == [reporter['username']]
            return set(saved['labels'])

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
            owner_widget = editor.get_by_test_id('sidebar-labels')
            reporter_widget = viewer.get_by_test_id('sidebar-labels')
            expect(reporter_widget).to_be_visible(timeout=30000)
            expect(reporter_widget.get_by_test_id('labels-edit')).to_have_count(0)
            assert stored_labels() == set()

            def choose(*names):
                choose_labels(editor, owner_widget, mr['title'], *names)

            def change(action, mode, expected, **markers):
                request = assert_label_change(editor, owner_widget, action, mode, expected, **markers)
                assert stored_labels() == set(expected)
                return request

            change(lambda: choose(parent_name), 'REPLACE', parent_state, native_insert=native)
            change(lambda: choose(grandparent_name), 'REPLACE', parent_state | grandparent_state, native_insert=native)
            change(lambda: choose(ancestor_name), 'REPLACE',
                   parent_state | grandparent_state | ancestor_state, native_insert=native)
            change(lambda: remove_label(owner_widget, grandparent_name), 'REMOVE',
                   parent_state | ancestor_state, native_delete=native)
            all_selected = parent_state | ancestor_state | local_state
            request = change(lambda: choose(local['name']), 'REPLACE', all_selected, native_insert=native)

            variables = request['variables']['input']
            variables['operationMode'] = 'REMOVE'
            variables['labelIds'] = [f"gid://gitlab/GroupLabel/{ancestor['id']}",
                                     f"gid://gitlab/ProjectLabel/{local['id']}"]
            status, writer, denied = graphql(viewer, request, DELETE_WRITER)
            assert status == 200 and writer is None and not denied.get('errors')
            assert denied['data']['updateIssuableLabels']['errors'] == []
            remaining = denied['data']['updateIssuableLabels']['issuable']['labels']['nodes']
            assert {label['title'] for label in remaining} == set(all_selected)
            assert stored_labels() == set(all_selected)

            change(lambda: choose(ancestor_name, local['name']), 'REPLACE', parent_state, native_delete=native)
            request = change(lambda: choose(parent_name, ancestor_name), 'REPLACE',
                             ancestor_state, native_insert=native, native_delete=native)
            variables = request['variables']['input']
            variables.update(operationMode='APPEND', labelIds=[f"gid://gitlab/GroupLabel/{sibling['id']}"])
            status, writer, outside = graphql(editor, request, WRITER)
            assert status == 200 and writer is None and not outside.get('errors')
            assert outside['data']['updateIssuableLabels']['errors'] == []
            assert [label['title'] for label in outside['data']['updateIssuableLabels']['issuable']['labels']['nodes']] == [
                ancestor_name,
            ]
            assert stored_labels() == {ancestor_name}

    with sync_playwright() as playwright:
        with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
            with grouped_merge_request(args, owner, reporter) as (fixture, labels):
                with ce_browser.gateway(args.gateway, fixture[0], fixture[0]) as (port, _):
                    run(browser, port, fixture, labels, False)
            with grouped_merge_request(args, owner, reporter) as (fixture, labels):
                with test_instance(args, merge_request_id=fixture[2]['id'],
                                   manage_merge_request_metadata=True, stock_gitaly=True) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, fixture[0]) as (port, _):
                        run(browser, port, fixture, labels, True)
    return {'original_sidebar_adds_and_removes_immediate_parent_label_through_rust': True,
            'original_sidebar_adds_and_removes_grandparent_label_through_rust': True,
            'original_sidebar_adds_and_removes_root_ancestor_label_through_rust': True,
            'original_sidebar_bulk_removes_project_and_inherited_labels_and_preserves_retained_label': True,
            'unrelated_sibling_label_remains_unassignable': True,
            'assigned_reporter_bulk_removal_returns_success_without_change_in_both_builds': True,
            'graphql_independent_rest_and_reloaded_sidebar_match': True,
            'postgresql_checks_live_ancestry_and_rejects_native_unrelated_sibling_writes': True,
            'postgresql_rejects_the_entire_mixed_scope_bulk_deletion': True,
            'postgresql_rollback_restores_exact_label_link': True,
            'private_fixture_projects_removed_and_groups_scheduled_for_deletion': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    fixtures = [json.loads(path.read_text()) for path in (args.ce, args.peer_ce)]
    print(json.dumps(exercise(args, *fixtures), indent=2))
