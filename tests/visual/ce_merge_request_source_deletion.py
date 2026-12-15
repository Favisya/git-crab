"""Compare source branch removal via the original CE merge widget and background worker."""

import argparse
import base64
import json
import os
from pathlib import Path
import tempfile
from urllib.error import HTTPError
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_fork_merge_request_fast_forward import wait_for
from ce_merge_request_comments import merge_request_fixture
from ce_native_branch import ce_browser, test_instance
from ce_work_item_updates import PIN
from fixture import api, git


def exercise(args, owner, peer):
    with merge_request_fixture(args, owner, peer) as (base, project, _, _):
        api(owner, project, 'PUT', {'merge_method': 'ff', 'squash_option': 'never'})
        branches = project + '/repository/branches/'
        old_source = api(owner, branches + 'docs-update')['commit']['id']
        old_target = api(owner, branches + 'main')['commit']['id']
        assert old_source != old_target

        def submit(browser, stale, native):
            tag = 'forge-delete-' + uuid4().hex[:12]
            source, target = tag + '-source', tag + '-target'
            for name, sha in ((source, old_source), (target, old_target)):
                assert api(owner, branches.rstrip('/'), 'POST', {'branch': name, 'ref': sha})['commit']['id'] == sha
            review = api(owner, project + '/merge_requests', 'POST', {
                'title': 'Remove source after merging', 'source_branch': source, 'target_branch': target,
                'remove_source_branch': False,
            })
            review_api = project + f"/merge_requests/{review['iid']}"
            route = f"/{args.project}/-/merge_requests/{review['iid']}"
            wait_for(lambda: api(owner, review_api)['detailed_merge_status'] == 'mergeable',
                     'source branch fixture did not become mergeable')

            mode = 'stale' if stale else 'current'
            new_head = None
            with test_instance(args, merge_id=review['id'], source_deletion=mode, stock_gitaly=not native) as upstream:
                with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                    context = ce_browser.browser_context(browser, base, 'desktop', port)
                    try:
                        page = context.new_page()
                        ce_browser.sign_in(page, owner, base, True)
                        assert page.goto(base + route).ok
                        remove = page.locator('#remove-source-branch-input')
                        expect(remove).to_be_visible(timeout=20000)
                        if not remove.is_checked():
                            page.locator('label[for="remove-source-branch-input"]').click()
                        expect(remove).to_be_checked()
                        button = page.get_by_test_id('merge-button')
                        expect(button).to_be_enabled(timeout=20000)
                        with page.expect_response(lambda response: response.request.method == 'POST' and
                                                  urlsplit(response.url).path == route + '/merge',
                                                  timeout=60000) as submitted:
                            button.click()
                            if stale:
                                wait_for(lambda: api(owner, review_api)['state'] == 'merged',
                                         'merge did not commit before the newer push')
                                new_head = push_new_commit(owner, base, args.project, source, old_source)
                        response = submitted.value
                        assert response.status == 200, response.status
                        assert response.request.post_data_json['should_remove_source_branch'] is True
                        assert response.headers.get('x-forge-lab-source-delete-worker') == 'performed'
                        calls = response.headers.get('x-forge-lab-gitaly', '').split(',')
                        assert ('UserFFBranch' in calls) == native, calls
                        assert ('UserDeleteBranch' in calls) == (native and not stale), calls
                        assert page.reload(wait_until='domcontentloaded').ok
                        expect(page.get_by_test_id('merged-status-content')).to_be_visible(timeout=20000)
                    finally:
                        context.close()

            assert api(owner, branches + target)['commit']['id'] == old_source
            stored = api(owner, review_api)
            assert stored['state'] == 'merged' and stored['should_remove_source_branch'] is True, stored
            if stale:
                assert new_head and new_head != old_source
                assert api(owner, branches + source)['commit']['id'] == new_head
            else:
                try:
                    api(owner, branches + source)
                except HTTPError as error:
                    assert error.code == 404, error.code
                else:
                    raise AssertionError('the requested source branch still exists')
            return {'merged_shown': True, 'source_retained': stale, 'target_is_original_source': True}

        with sync_playwright() as driver, driver.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
            current = submit(browser, False, False)
            assert submit(browser, False, True) == current
            stale = submit(browser, True, False)
            assert submit(browser, True, True) == stale
    return {'stock_and_rust_delete_unchanged_sources': True,
            'stock_and_rust_preserve_new_commit_before_deferred_worker': True,
            'original_worker_ran_on_both_targets': True,
            'rust_executes_fast_forward_and_conditional_branch_delete': True}


def push_new_commit(owner, base, project, branch, expected):
    identity = base64.b64encode(f"{owner['username']}:{owner['token']}".encode()).decode()
    env = {'GIT_TERMINAL_PROMPT': '0', 'GIT_CONFIG_COUNT': '1',
           'GIT_CONFIG_KEY_0': 'http.extraHeader', 'GIT_CONFIG_VALUE_0': 'Authorization: Basic ' + identity}
    with tempfile.TemporaryDirectory(prefix='ce-deferred-source-delete-') as directory:
        root = Path(directory)
        git(root, 'clone', '--quiet', '--single-branch', '--branch', branch, f'{base}/{project}.git', '.', env=env)
        assert git(root, 'rev-parse', 'HEAD') == expected
        (root / 'NEW-SOURCE.md').write_text('The source received this commit after merge.\n')
        git(root, 'add', 'NEW-SOURCE.md')
        git(root, '-c', 'user.name=Source Branch QA', '-c', 'user.email=qa@example.invalid',
            'commit', '-m', 'Keep source work published after merge [ci skip]')
        git(root, 'push', 'origin', f'HEAD:refs/heads/{branch}', env=env)
        return git(root, 'rev-parse', 'HEAD')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    options = parser.parse_args()
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(options, json.loads(options.ce.read_text()),
                              json.loads(options.peer_ce.read_text())), indent=2))
