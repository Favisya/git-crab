"""Compare fast-forward or merge commit from a private fork in the original CE widget."""
import argparse
import base64
import json
import os
from pathlib import Path
import tempfile
import time
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import merge_request_fixture
from ce_native_branch import ce_browser, test_instance
from ce_work_item_updates import PIN
from fixture import api, git, prepare


def wait_for(check, description):
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(.4)
    raise AssertionError(description)


def exercise(args, owner, author):
    with merge_request_fixture(args, owner, author) as (base, project, _, _):
        method = 'merge' if args.merge_commit else 'ff'
        rpc = 'UserMergeBranch' if args.merge_commit else 'UserFFBranch'
        settings = {'merge_method': method}
        if args.squash:
            settings['squash_option'] = 'always'
        api(owner, project, 'PUT', settings)
        api(owner, project + '/members', 'POST', {'user_id': api(author, '/user')['id'], 'access_level': 30})
        fork = api(author, project + '/fork', 'POST', {'visibility': 'private'})
        assert fork['visibility'] == 'private'
        fork_api = f"/projects/{fork['id']}"
        try:
            wait_for(lambda: api(author, fork_api)['import_status'] == 'finished', 'fork import did not finish')
            suffix = uuid4().hex[:8]
            sources = [f'ff-fork-{kind}-{suffix}' for kind in ('stock', 'rust')]
            targets = [ref.replace('ff-fork-', 'ff-upstream-') for ref in sources]
            old = api(owner, project + '/repository/branches/main')['commit']['id']
            identity = base64.b64encode(f"{author['username']}:{author['token']}".encode()).decode()
            target_identity = base64.b64encode(f"{owner['username']}:{owner['token']}".encode()).decode()
            upstream_head = old
            with tempfile.TemporaryDirectory(prefix='ce-fork-ff-') as work:
                prepare(Path(work))
                (Path(work) / 'FORK-ONLY.md').write_text('This commit starts in the fork.\n')
                git(Path(work), 'add', 'FORK-ONLY.md')
                git(Path(work), '-c', 'user.name=Fork QA', '-c', 'user.email=qa@example.invalid',
                    'commit', '-m', 'Fork-only change')
                head = git(Path(work), 'rev-parse', 'docs-update')
                assert old != head
                git(Path(work), 'push', f"{base}/{fork['path_with_namespace']}.git",
                    *(f"docs-update:refs/heads/{ref}" for ref in sources), env={
                        'GIT_TERMINAL_PROMPT': '0', 'GIT_CONFIG_COUNT': '1',
                        'GIT_CONFIG_KEY_0': 'http.extraHeader',
                        'GIT_CONFIG_VALUE_0': 'Authorization: Basic ' + identity,
                    })
                if args.merge_commit:
                    git(Path(work), 'checkout', '-b', 'upstream-change', 'main')
                    (Path(work) / 'UPSTREAM-ONLY.md').write_text('This commit starts upstream.\n')
                    git(Path(work), 'add', 'UPSTREAM-ONLY.md')
                    git(Path(work), '-c', 'user.name=Upstream QA', '-c', 'user.email=qa@example.invalid',
                        'commit', '-m', 'Upstream-only change')
                    upstream_head = git(Path(work), 'rev-parse', 'HEAD')
                    assert git(Path(work), 'merge-base', upstream_head, head) == old
                    git(Path(work), 'push', f'{base}/{args.project}.git',
                        f'upstream-change:refs/heads/merge-fixture-{suffix}', env={
                            'GIT_TERMINAL_PROMPT': '0', 'GIT_CONFIG_COUNT': '1',
                            'GIT_CONFIG_KEY_0': 'http.extraHeader',
                            'GIT_CONFIG_VALUE_0': 'Authorization: Basic ' + target_identity,
                        })

            try:
                api(owner, project + '/repository/commits/' + head)
            except HTTPError as error:
                assert error.code == 404, error.code
            else:
                raise AssertionError('fork commit already exists upstream before creating its merge request')

            def make_review(source, target):
                branches = project + '/repository/branches'
                assert api(owner, branches, 'POST',
                           {'branch': target, 'ref': upstream_head})['commit']['id'] == upstream_head
                api(owner, project + '/protected_branches', 'POST',
                    {'name': target, 'push_access_level': 40, 'merge_access_level': 40})
                try:
                    review = api(author, fork_api + '/merge_requests', 'POST', {
                        'target_project_id': args.id, 'source_branch': source, 'target_branch': target,
                        'title': 'Merge work from a direct fork', 'remove_source_branch': False, 'squash': False,
                    })
                except HTTPError as error:
                    raise AssertionError((error.code, error.read().decode())) from error
                assert review['target_project_id'] == args.id and review['source_project_id'] == fork['id']
                return review

            reviews = [make_review(source, target) for source, target in zip(sources, targets, strict=True)]

            def merge(browser, port, review, native):
                path = '/' + args.project + f"/-/merge_requests/{review['iid']}"
                reference = project + f"/merge_requests/{review['iid']}"
                target = review['target_branch']
                source = review['source_branch']
                read_target = project + '/repository/branches/' + target
                wait_for(lambda: api(owner, reference)['detailed_merge_status'] == 'mergeable',
                         'the protected target did not become mergeable for its owner')
                if args.merge_commit and args.squash:
                    diff = api(owner, reference)['diff_refs']
                    assert diff == {'start_sha': upstream_head, 'base_sha': old, 'head_sha': head}, diff
                readonly = ce_browser.browser_context(browser, base, 'desktop', port)
                member = ce_browser.browser_context(browser, base, 'desktop', port)
                try:
                    author_page = readonly.new_page()
                    ce_browser.sign_in(author_page, author, base, True)
                    assert author_page.goto(base + path).ok
                    expect(author_page.get_by_test_id('merge-button')).to_have_count(0)

                    page = member.new_page()
                    ce_browser.sign_in(page, owner, base, True)
                    assert page.goto(base + path).ok
                    button = page.get_by_test_id('merge-button')
                    expect(button).to_be_enabled(timeout=20000)
                    with page.expect_response(lambda response: response.request.method == 'POST' and
                                              urlsplit(response.url).path == path + '/merge') as submitted:
                        button.click()
                    response = submitted.value
                    assert response.status == 200, response.status
                    observed = response.headers.get('x-forge-lab-gitaly', '').split(',')
                    assert (rpc in observed) == native, response.json()
                    if args.squash:
                        assert ('UserSquash' in observed) == native, (observed, response.json())
                    wait_for(lambda: api(owner, reference)['state'] == 'merged', 'merge request did not become merged')
                    assert page.reload(wait_until='domcontentloaded').ok
                    expect(page.get_by_test_id('merged-status-content')).to_be_visible(timeout=20000)
                    tip = api(owner, read_target)['commit']
                    stored = api(owner, reference)
                    squash_id = stored.get('squash_commit_sha') if args.squash else None
                    commit_data = {}
                    files = ['FORK-ONLY.md']
                    if args.squash:
                        assert squash_id and squash_id != head
                        squash = api(owner, project + '/repository/commits/' + squash_id)
                        assert squash['parent_ids'] == [upstream_head], squash['parent_ids']
                        commit_data = {key: squash[key] for key in ('author_name', 'author_email',
                                                                  'committer_name', 'committer_email', 'message')}
                        files.append('CONFIG.md')
                    if args.merge_commit:
                        assert tip['parent_ids'] == [upstream_head, squash_id or head], tip['parent_ids']
                        assert stored['merge_commit_sha'] == tip['id']
                        files.append('UPSTREAM-ONLY.md')
                    else:
                        assert tip['id'] == (squash_id or head)
                    assert api(author, fork_api + '/repository/branches/' + source)['commit']['id'] == head
                    for name in files:
                        row = api(owner, project + f'/repository/files/{name}?ref=' + target)
                        assert row['commit_id'] == tip['id'] and row['size'] > 0
                    tree = api(owner, project + '/repository/tree?recursive=true&ref=' + target)
                    return response.status, tree, commit_data
                finally:
                    readonly.close()
                    member.close()

            with sync_playwright() as p, p.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                with ce_browser.gateway(args.gateway, base, base) as (port, _):
                    stock = merge(browser, port, reviews[0], False)
                with test_instance(args, merge_id=reviews[1]['id']) as upstream:
                    with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                        assert merge(browser, port, reviews[1], True) == stock
        finally:
            request = Request(base + '/api/v4' + fork_api, method='DELETE',
                              headers={'PRIVATE-TOKEN': author['token']})
            with urlopen(request, timeout=30) as response:
                assert response.status == 202
    checks = {'commit_starts_only_in_fork': True,
              'target_tree_and_retained_fork_ref_match': True,
              'protected_target_has_no_developer_merge_action': True}
    if args.merge_commit and args.squash:
        return checks | {'divergent_squash_and_merge_commit_both_execute_in_rust': True,
                         'squash_parent_is_previous_target_and_merge_uses_squash_sha': True,
                         'squash_commit_identity_and_message_match': True}
    if args.merge_commit:
        return checks | {'cross_fork_merge_button_uses_rust_merge_commit': True,
                         'both_parent_shas_and_target_merge_commit_match': True}
    if args.squash:
        return checks | {'cross_fork_squash_and_fast_forward_both_execute_in_rust': True,
                         'one_parent_and_squash_commit_identity_and_message_match': True}
    return checks | {'cross_fork_merge_button_uses_rust_fast_forward': True,
                     'target_ref_advances_to_exact_source_sha': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    parser.add_argument('--merge-commit', action='store_true', help='Use divergent branches and merge commit mode')
    parser.add_argument('--squash', action='store_true', help='Require squash in the selected merge mode')
    options = parser.parse_args()
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(options, json.loads(options.ce.read_text()),
                              json.loads(options.peer_ce.read_text())), indent=2))
