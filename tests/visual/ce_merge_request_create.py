"""Compare intra-project MR creation from the original CE form."""
import argparse
import json
import os
from pathlib import Path
from urllib.parse import urlencode, urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import merge_request_fixture
from ce_native_branch import ce_browser, test_instance
from ce_work_item_updates import PIN
from fixture import api, git


def exercise(args, owner, peer):
    with merge_request_fixture(args, owner, peer) as (base, project, fixture, _):
        api(owner, project + '/members', 'POST', {'user_id': api(peer, '/user')['id'], 'access_level': 20})
        endpoint = project + '/merge_requests'
        route = '/' + args.project + '/-/merge_requests'
        suffix = uuid4().hex[:8]
        refs = ['mr-create-stock-' + suffix, 'mr-create-rust-' + suffix]
        for ref in refs:
            api(owner, project + '/repository/branches', 'POST', {'branch': ref, 'ref': fixture['source_branch']})

        def run(browser, port, ref, native):
            target = fixture['target_branch']
            title = 'Create review from the original CE form'
            markdown = 'Review the **configuration guide** before merging.'
            form = base + route + '/new?' + urlencode({
                'merge_request[source_branch]': ref, 'merge_request[target_branch]': target,
            })
            context = ce_browser.browser_context(browser, base, 'desktop', port)
            outsider = ce_browser.browser_context(browser, base, 'desktop', port)
            try:
                page = context.new_page()
                ce_browser.sign_in(page, owner, base, True)
                assert page.goto(form, wait_until='domcontentloaded').ok
                page.get_by_test_id('issuable-form-title-field').fill(title)
                editor = page.locator('#merge_request_description:visible')
                switch = page.get_by_test_id('issuable-form-description-field').get_by_role(
                    'button', name='Switch to plain text editing')
                expect(editor.or_(switch)).to_be_visible(timeout=30000)
                if not editor.is_visible():
                    switch.click()
                editor.fill(markdown)
                button = page.get_by_test_id('issuable-create-button')
                button.focus()
                with page.expect_response(lambda response: urlsplit(response.url).path == route and
                                          response.request.method == 'POST', timeout=30000) as submitted:
                    page.keyboard.press('Enter')
                response = submitted.value
                assert response.status in (302, 303), response.status
                assert response.headers.get('x-forge-lab-merge-request-create') == ('rust' if native else None)
                iid = int(urlsplit(response.headers['location']).path.rsplit('/', 1)[-1])
                assert page.goto(base + route + f'/{iid}', wait_until='domcontentloaded').ok
                expect(page.get_by_role('heading', name=title)).to_be_visible(timeout=30000)
                expect(page.locator('main strong').filter(has_text='configuration guide')).to_be_visible()
                result = api(peer, endpoint + f'/{iid}')
                assert result['author']['username'] == owner['username'] and result['state'] == 'opened'
                assert (result['source_branch'], result['target_branch']) == (ref, target)
                assert (result['source_project_id'], result['target_project_id']) == (args.id, args.id)
                assert (result['title'], result['description'], result['sha']) == (title, markdown, fixture['sha'])
                other = outsider.new_page()
                ce_browser.sign_in(other, peer, base, True)
                view = other.goto(form, wait_until='domcontentloaded')
                assert view.status in (403, 404), view.status
                assert other.goto(base + route + f'/{iid}', wait_until='domcontentloaded').ok
                refused = other.evaluate('''async ({ path, attributes }) => {
                    const response = await fetch(path, {
                        method: 'POST',
                        headers: {
                            'Accept': 'application/json',
                            'Content-Type': 'application/json',
                            'X-CSRF-Token': document.querySelector('meta[name="csrf-token"]').content,
                        },
                        body: JSON.stringify({ merge_request: attributes }),
                    });
                    return [response.status, response.headers.get('x-forge-lab-merge-request-create')];
                }''', {'path': route, 'attributes': {
                    'source_branch': ref, 'target_branch': target, 'title': 'Refused creation',
                }})
                assert refused[0] in (403, 404) and refused[1] is None, refused
                rows = api(owner, endpoint + '?' + urlencode({'source_branch': ref, 'state': 'opened'}))
                assert [row['id'] for row in rows] == [result['id']]
                return response.status, view.status, refused[0]
            finally:
                outsider.close()
                context.close()

        with sync_playwright() as p, p.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
            with ce_browser.gateway(args.gateway, base, base) as (port, _):
                stock = run(browser, port, refs[0], False)
            with test_instance(args, merge_request_create_probe=refs[1]) as upstream:
                with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                    assert run(browser, port, refs[1], True) == stock
    return {'ordinary_merge_request_created_from_ce_form_in_rust': True,
            'author_iid_branches_markdown_and_commit_match_rest': True,
            'reporter_form_and_post_refused': list(stock[1:]),
            'rust_insert_rolls_back_in_ce_transaction': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    options = parser.parse_args()
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(options, json.loads(options.ce.read_text()),
                              json.loads(options.peer_ce.read_text())), indent=2))
