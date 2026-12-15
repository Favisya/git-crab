"""Compare subscription changes from the original CE merge request notification button."""
import argparse
import json
import os
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import merge_request_fixture
from ce_native_branch import ce_browser, graphql, graphql_operation, test_instance
from ce_work_item_updates import PIN
from fixture import api, git


WRITER = 'x-forge-lab-merge-request-subscription'
OPERATION = 'mergeRequestSetSubscription'


def exercise(args, owner, reporter):
    reporter_id = api(reporter, '/user')['id']
    query = (args.upstream / 'app/assets/javascripts/sidebar/queries/'
             'update_merge_request_subscription.mutation.graphql').read_text()

    def add_reporter(project):
        return api(owner, project + '/members', 'POST', {'user_id': reporter_id, 'access_level': 20})

    def run(browser, port, fixture, native):
        base, project, mr, _ = fixture
        project_path = args.project
        path = project + f"/merge_requests/{mr['iid']}"
        url = base + '/' + project_path + f"/-/merge_requests/{mr['iid']}"
        owner_subscribed = api(owner, path)['subscribed']
        request = Request(base + '/api/v4' + project + f'/members/{reporter_id}',
                          method='DELETE', headers={'PRIVATE-TOKEN': owner['token']})
        with urlopen(request, timeout=20) as response:
            assert response.status == 204

        session = ce_browser.browser_context(browser, base, 'desktop', port)
        try:
            page = session.new_page()
            ce_browser.sign_in(page, reporter, base, True)
            payload = {'operationName': OPERATION, 'query': query, 'variables': {
                'fullPath': project_path, 'iid': str(mr['iid']), 'subscribedState': True,
            }}
            status, writer, denied = graphql(page, payload, WRITER)
            assert status == 200 and writer is None and denied.get('errors')
            try:
                api(reporter, path)
            except HTTPError as error:
                assert error.code == 404
            else:
                raise AssertionError('Removed member could read the private merge request')

            add_reporter(project)
            assert api(reporter, path)['subscribed'] is False
            assert page.goto(url, wait_until='domcontentloaded').ok
            expect(page.get_by_role('heading', name=mr['title'])).to_be_visible(timeout=30000)
            toggle = page.get_by_test_id('subscribe-button').filter(visible=True)
            expect(toggle).to_have_attribute('aria-pressed', 'false', timeout=30000)

            for desired in (True, False, True):
                with page.expect_response(
                        lambda response: graphql_operation(response, OPERATION) is not None) as event:
                    toggle.click()
                response = event.value
                assert response.status == 200
                index, operation = graphql_operation(response, OPERATION)
                assert operation['variables']['subscribedState'] is desired
                body = response.json()
                mutation = (body if index is None else body[index])['data']['updateIssuableSubscription']
                assert mutation['errors'] == [] and mutation['issuable']['subscribed'] is desired
                assert response.headers.get(WRITER) == ('rust' if native else None)
                assert api(reporter, path)['subscribed'] is desired
                assert api(owner, path)['subscribed'] == owner_subscribed
                assert page.reload(wait_until='domcontentloaded').ok
                expect(toggle).to_have_attribute('aria-pressed', str(desired).lower(), timeout=30000)
            return [error['message'] for error in denied['errors']]
        finally:
            session.close()

    with sync_playwright() as playwright:
        with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
            with merge_request_fixture(args, owner, reporter) as fixture:
                add_reporter(fixture[1])
                with ce_browser.gateway(args.gateway, fixture[0], fixture[0]) as (port, _):
                    stock = run(browser, port, fixture, False)
            with merge_request_fixture(args, owner, reporter) as fixture:
                add_reporter(fixture[1])
                # Scope the candidate to the subscriber, whose Reporter role permits only a personal setting.
                args.owner, args.peer = reporter['username'], owner['username']
                with test_instance(args, merge_request_id=fixture[2]['id'],
                                   manage_merge_request_metadata=True, stock_gitaly=True) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, fixture[0]) as (port, _):
                        assert run(browser, port, fixture, True) == stock
    return {'original_notifications_button_creates_and_changes_subscription_in_rust': True,
            'removed_member_cannot_subscribe_to_private_merge_request': True,
            'reporter_changes_only_own_subscription': True,
            'graphql_independent_rest_and_reloaded_button_match': True,
            'subscription_insert_and_update_roll_back_in_rails_transaction': True,
            'private_fixture_projects_removed': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(args, json.loads(args.ce.read_text()), json.loads(args.peer_ce.read_text())), indent=2))
