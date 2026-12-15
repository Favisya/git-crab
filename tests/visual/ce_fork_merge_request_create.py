"""Compare creation from a private direct fork through the original CE form."""
import argparse
import base64
from hashlib import sha256
import json
import os
from pathlib import Path
import tempfile
import time
from urllib.parse import urlencode, urlsplit
from urllib.request import Request, urlopen
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import merge_request_fixture
from ce_native_branch import ce_browser, test_instance
from ce_work_item_updates import PIN
from fixture import api, git, prepare


def exercise(args, owner, author):
    with merge_request_fixture(args, owner, author) as (base, target_api, sample, _):
        target_id, target_path = args.id, args.project
        author_id = api(author, '/user')['id']
        api(owner, target_api + '/members', 'POST', {'user_id': author_id, 'access_level': 30})
        fork = api(author, target_api + '/fork', 'POST', {'visibility': 'private'})
        fork_api = f"/projects/{fork['id']}"
        try:
            assert fork['visibility'] == 'private'
            for _ in range(90):
                imported = api(author, fork_api)
                if imported['import_status'] == 'finished':
                    break
                assert imported['import_status'] != 'failed'
                time.sleep(1)
            else:
                raise AssertionError('fork was not imported within 90 seconds')

            args.id, args.project = fork['id'], fork['path_with_namespace']
            args.owner, args.peer = author['username'], owner['username']
            digest = sha256(str(args.id).encode()).hexdigest()
            args.relative_path = f'@hashed/{digest[:2]}/{digest[2:4]}/{digest}.git'
            suffix = uuid4().hex[:8]
            refs = [f'create-fork-{kind}-{suffix}' for kind in ('stock', 'rust')]
            identity = base64.b64encode(f"{author['username']}:{author['token']}".encode()).decode()
            with tempfile.TemporaryDirectory(prefix='ce-fork-mr-') as work:
                prepare(Path(work))
                git(Path(work), 'push', f'{base}/{args.project}.git',
                    *(f"docs-update:refs/heads/{ref}" for ref in refs), env={
                        'GIT_TERMINAL_PROMPT': '0', 'GIT_CONFIG_COUNT': '1',
                        'GIT_CONFIG_KEY_0': 'http.extraHeader',
                        'GIT_CONFIG_VALUE_0': 'Authorization: Basic ' + identity,
                    })

            route = '/' + args.project + '/-/merge_requests'
            redirect = '/' + target_path + '/-/merge_requests/'
            endpoint = target_api + '/merge_requests'
            target = sample['target_branch']
            title = 'Review a change from a direct fork'
            markdown = 'Review the **fork-specific change** before merging.'

            def run(browser, port, ref, native):
                form = base + route + '/new?' + urlencode({
                    'merge_request[source_branch]': ref, 'merge_request[target_branch]': target,
                    'merge_request[target_project_id]': target_id,
                })
                anonymous = ce_browser.browser_context(browser, base, 'desktop', port)
                context = ce_browser.browser_context(browser, base, 'desktop', port)
                try:
                    visitor = anonymous.new_page()
                    visitor.goto(form, wait_until='domcontentloaded')
                    assert urlsplit(visitor.url).path == '/users/sign_in', visitor.url

                    page = context.new_page()
                    ce_browser.sign_in(page, author, base, True)
                    assert page.goto(form, wait_until='domcontentloaded').ok
                    page.get_by_test_id('issuable-form-title-field').fill(title)
                    editor = page.locator('#merge_request_description:visible')
                    switch = page.get_by_test_id('issuable-form-description-field').get_by_role(
                        'button', name='Switch to plain text editing')
                    expect(editor.or_(switch)).to_be_visible(timeout=30000)
                    if not editor.is_visible():
                        switch.click()
                    editor.fill(markdown)
                    with page.expect_response(lambda response: urlsplit(response.url).path == route and
                                              response.request.method == 'POST', timeout=30000) as submitted:
                        page.get_by_test_id('issuable-create-button').click()
                    response = submitted.value
                    assert response.status in (302, 303), response.status
                    assert response.headers.get('x-forge-lab-merge-request-create') == ('rust' if native else None)
                    path = urlsplit(response.headers['location']).path
                    assert path.startswith(redirect), path
                    iid = int(path.rsplit('/', 1)[-1])
                    assert page.goto(base + path, wait_until='domcontentloaded').ok
                    expect(page.get_by_role('heading', name=title)).to_be_visible(timeout=30000)
                    expect(page.locator('main strong').filter(has_text='fork-specific change')).to_be_visible()
                    row = api(owner, endpoint + f'/{iid}')
                    assert (row['source_project_id'], row['target_project_id']) == (args.id, target_id)
                    assert (row['source_branch'], row['target_branch']) == (ref, target)
                    assert (row['title'], row['description'], row['sha']) == (title, markdown, sample['sha'])
                    assert row['author']['id'] == author_id and row['state'] == 'opened'
                    assert api(author, fork_api + '/merge_requests') == []
                    return response.status
                finally:
                    anonymous.close()
                    context.close()

            with sync_playwright() as p, p.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                with ce_browser.gateway(args.gateway, base, base) as (port, _):
                    stock = run(browser, port, refs[0], False)
                with test_instance(args, merge_request_create_probe=refs[1], merge_request_target_id=target_id) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                        assert run(browser, port, refs[1], True) == stock
        finally:
            request = Request(base + '/api/v4' + fork_api, method='DELETE',
                              headers={'PRIVATE-TOKEN': author['token']})
            with urlopen(request, timeout=30) as response:
                assert response.status == 202
    return {'original_fork_form_creates_merge_request_with_rust': True,
            'upstream_iid_author_refs_markdown_and_sha_match_rest': True,
            'anonymous_cannot_open_private_fork_form': True,
            'rust_fork_insert_rolls_back_in_ce_transaction': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    options = parser.parse_args()
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(options, json.loads(options.ce.read_text()),
                              json.loads(options.peer_ce.read_text())), indent=2))
