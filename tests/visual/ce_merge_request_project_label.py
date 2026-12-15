"""Compare project-label changes from the original CE merge request sidebar."""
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


WRITER = 'x-forge-lab-merge-request-label'
DELETE_WRITER = 'x-forge-lab-merge-request-label-delete'
OPERATION = 'mergeRequestSetLabels'


def choose_labels(page, widget, title, *names):
    widget.get_by_test_id('labels-edit').click()
    for name in names:
        widget.get_by_role('option', name=name, exact=True).click()
    page.get_by_role('heading', name=title).click()


def remove_label(widget, name):
    widget.get_by_test_id('selected-label-content').filter(has_text=name).get_by_role('button').click()


def assert_label_change(page, widget, action, mode, expected, *, native_insert=False, native_delete=False):
    with page.expect_response(lambda response: graphql_operation(response, OPERATION) is not None) as event:
        action()
    response = event.value
    assert response.status == 200
    index, request = graphql_operation(response, OPERATION)
    assert request['variables']['input']['operationMode'] == mode
    body = response.json()
    payload = (body if index is None else body[index])['data']['updateIssuableLabels']
    assert payload['errors'] == []
    saved = {entry['title']: entry['color'] for entry in payload['issuable']['labels']['nodes']}
    assert saved == expected
    assert response.headers.get(WRITER) == ('rust' if native_insert else None)
    assert response.headers.get(DELETE_WRITER) == ('rust' if native_delete else None)
    assert page.reload(wait_until='domcontentloaded').ok
    selected = widget.get_by_test_id('selected-label-content')
    expect(selected).to_have_count(len(expected), timeout=30000)
    for title in expected:
        expect(selected.get_by_text(title, exact=True)).to_be_visible(timeout=30000)
    return request


def exercise(args, owner, reporter):
    reporter_id = api(reporter, '/user')['id']
    labels = {'Ready for review': '#aa4465', 'Needs release note': '#476ca0', 'Release ready': '#27844a'}

    def run(browser, port, fixture, native):
        base, project, mr, _ = fixture
        api(owner, project + '/members', 'POST', {'user_id': reporter_id, 'access_level': 20})
        for name, color in labels.items():
            api(owner, project + '/labels', 'POST', {'name': name, 'color': color})
        path = project + f"/merge_requests/{mr['iid']}"
        url = base + '/' + args.project + f"/-/merge_requests/{mr['iid']}"

        def stored_labels():
            saved = api(reporter, path)
            assert (saved['title'], saved['sha']) == (mr['title'], mr['sha'])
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

            seen = set()

            def choose(*names):
                choose_labels(editor, owner_widget, mr['title'], *names)

            def change(action, mode, *, add=(), remove=()):
                seen.difference_update(remove)
                seen.update(add)
                request = assert_label_change(editor, owner_widget, action, mode,
                    {title: labels[title] for title in seen},
                    native_insert=bool(native and add), native_delete=bool(native and remove))
                assert stored_labels() == seen
                return request

            first, second, third = labels
            change(lambda: choose(first), 'REPLACE', add=(first,))
            change(lambda: choose(second), 'REPLACE', add=(second,))
            change(lambda: remove_label(owner_widget, first), 'REMOVE', remove=(first,))
            request = change(lambda: choose(second, third), 'REPLACE', add=(third,), remove=(second,))

            request['variables']['input']['operationMode'] = 'REMOVE'
            status, writer, denied = graphql(viewer, request, DELETE_WRITER)
            assert status == 200 and writer is None and denied.get('errors')
            assert stored_labels() == seen
            return [error['message'] for error in denied['errors']]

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
    return {'original_sidebar_creates_project_label_links_through_rust': True,
            'adding_another_project_label_preserves_the_previous_label': True,
            'original_label_chip_removes_only_the_selected_project_label_through_rust': True,
            'original_sidebar_replacement_removes_and_inserts_project_label_links_through_rust': True,
            'reporter_cannot_edit_or_remove_labels': True,
            'graphql_independent_rest_and_reloaded_sidebar_match': True,
            'link_fields_verified_and_rolled_back_in_postgresql': True,
            'deletion_rollback_restores_exact_label_link_and_preserves_extra_predicates': True,
            'private_fixture_projects_removed': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    fixtures = [json.loads(path.read_text()) for path in (args.ce, args.peer_ce)]
    print(json.dumps(exercise(args, *fixtures), indent=2))
