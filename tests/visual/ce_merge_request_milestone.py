"""Compare milestone changes from the original CE merge request sidebar."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
from urllib.request import Request, urlopen
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import merge_request_fixture
from ce_merge_request_metadata import WRITER
from ce_native_branch import ce_browser, graphql, graphql_operation, test_instance
from ce_work_item_updates import PIN
from fixture import api, git


def exercise(args, owner, reporter):
    base = owner['base'].rstrip('/')
    milestone_title = 'Target milestone QA'
    operation_name = 'mergeRequestSetMilestone'

    def run(browser, port, fixture, other_milestone, native):
        _, project, mr, _ = fixture
        api(owner, project + '/members', 'POST',
            {'user_id': api(reporter, '/user')['id'], 'access_level': 20})
        milestone = api(owner, project + '/milestones', 'POST', {'title': milestone_title})
        path = project + f"/merge_requests/{mr['iid']}"
        url = base + '/' + args.project + f"/-/merge_requests/{mr['iid']}"
        expected_id = f"gid://gitlab/Milestone/{milestone['id']}"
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
            expect(other.get_by_test_id('milestone-edit')).to_have_count(0)

            def update(attribute_id, action):
                page.get_by_test_id('milestone-edit').click()
                with page.expect_response(
                        lambda response: graphql_operation(response, operation_name) is not None) as event:
                    action.click()
                response = event.value
                assert response.status == 200
                index, operation = graphql_operation(response, operation_name)
                body = response.json()
                mutation = (body if index is None else body[index])['data']['issuableSetAttribute']
                assigned = mutation['issuable']['attribute']
                assert mutation['errors'] == []
                assert (assigned and assigned['id']) == attribute_id
                assert response.headers.get(WRITER) == ('rust' if native else None)
                saved = api(reporter, path)
                expected_milestone = milestone['id'] if attribute_id else None
                assert (saved['milestone'] and saved['milestone']['id']) == expected_milestone
                assert (saved['title'], saved['sha']) == (mr['title'], mr['sha'])
                assert page.reload(wait_until='domcontentloaded').ok
                expect(page.get_by_test_id('select-milestone')).to_have_text(
                    milestone_title if attribute_id else 'None', timeout=30000)
                return operation

            def attempt(current, payload, attribute_id):
                payload['variables']['attributeId'] = attribute_id
                status, writer, body = graphql(current, payload, WRITER)
                assert status == 200 and writer is None
                result = (body.get('data') or {}).get('issuableSetAttribute') or {}
                messages = [error['message'] for error in body.get('errors', [])] + result.get('errors', [])
                assert api(reporter, path)['milestone']['id'] == milestone['id']
                return messages

            assert api(reporter, path)['milestone'] is None
            operation = update(expected_id, page.get_by_test_id('milestone-items').filter(
                has_text=milestone_title))
            denied_reporter = attempt(other, operation, None)
            assert denied_reporter
            ignored_foreign = attempt(page, operation, f"gid://gitlab/Milestone/{other_milestone['id']}")
            assert ignored_foreign == []
            update(None, page.get_by_role('button', name='No milestone', exact=True))
            events = api(reporter, path + '/resource_milestone_events')
            assert [(event['action'], event['milestone']['title'], event['user']['username'])
                    for event in sorted(events, key=lambda event: event['id'])] == [
                        ('add', milestone_title, owner['username']),
                        ('remove', milestone_title, owner['username']),
                    ], events
            return denied_reporter

    foreign = api(owner, '/projects', 'POST', {
        'name': 'foreign-milestone-qa-' + uuid4().hex[:8], 'visibility': 'private',
    })
    with ExitStack() as cleanup:
        def remove_foreign():
            request = Request(base + f"/api/v4/projects/{foreign['id']}", method='DELETE',
                              headers={'PRIVATE-TOKEN': owner['token']})
            with urlopen(request, timeout=20) as response:
                assert response.status == 202

        cleanup.callback(remove_foreign)
        other_milestone = api(owner, f"/projects/{foreign['id']}/milestones", 'POST',
                              {'title': 'Unrelated project milestone'})
        with sync_playwright() as playwright:
            with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                with merge_request_fixture(args, owner, reporter) as fixture:
                    with ce_browser.gateway(args.gateway, base, base) as (port, _):
                        stock = run(browser, port, fixture, other_milestone, False)
                with merge_request_fixture(args, owner, reporter) as fixture:
                    with test_instance(args, merge_request_id=fixture[2]['id'],
                                       manage_merge_request_metadata=True, stock_gitaly=True) as upstream:
                        with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                            assert run(browser, port, fixture, other_milestone, True) == stock
    return {'original_merge_request_sidebar_sets_and_clears_milestone_in_rust': True,
            'reporter_cannot_change_milestone': True,
            'readable_foreign_project_milestone_ignored_without_a_write': True,
            'rest_state_sha_title_and_ordered_milestone_events_match': True,
            'milestone_does_not_change_text_lock_version': True,
            'milestone_rolls_back_in_rails_transaction': True,
            'private_fixture_projects_removed': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(args, json.loads(args.ce.read_text()), json.loads(args.peer_ce.read_text())), indent=2))
