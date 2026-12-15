"""Compare mirror and depend with GitLab CE using a real Runner and Git pushes."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import tempfile
import time
from urllib.parse import quote, urlencode
from uuid import uuid4

from ci_rules import run_job
from run import PIN, api, git, server, smoke


def exercise(root, env, base, username, token, args, cleanup):
    label = 'ci-' + args.strategy + '-' + uuid4().hex[:8]

    def call(path, method='GET', data=None, expected=200):
        code, result = api(base, token, path, method, data)
        assert code == expected, (method, path, code, expected)
        return result

    def wait(check, what):
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            if data := check():
                return data
            time.sleep(.25)
        raise AssertionError(what)

    project = (call('/projects/' + quote(args.project, safe='')) if args.project else
               call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                          'initialize_with_readme': True}, 201))
    assert project['visibility'] == 'private'
    scope = f"/projects/{project['id']}"
    if not args.project:
        cleanup.callback(call, scope, 'DELETE', expected=202)
    remote = base + '/' + project['path_with_namespace'] + '.git'
    work = root / 'client'
    branches = []
    smoke.git(env, 'init', '-b', 'main', work)

    downstream, downstream_source = project, 'parent_pipeline'
    child_work, child_remote, child_scope = work, remote, scope
    if args.cross_project:
        downstream = call('/projects', 'POST', {'name': label + '-target', 'visibility': 'private',
                          'initialize_with_readme': True, 'default_branch': 'main',
                          'auto_devops_enabled': False}, 201)
        downstream_source = 'pipeline'
        child_work = root / 'downstream'
        child_scope = f"/projects/{downstream['id']}"
        cleanup.callback(call, child_scope, 'DELETE', expected=202)
        child_remote = base + '/' + downstream['path_with_namespace'] + '.git'
        smoke.git(env, 'init', '-b', 'main', child_work)

    def publish(checkout, url, path, branch):
        smoke.git(env, 'add', '.', cwd=checkout)
        smoke.git(env, '-c', 'user.name=CI QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', f'Pipeline strategy fixture for {branch}', cwd=checkout)
        sha = git(checkout, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', url, 'HEAD:refs/heads/' + branch, cwd=checkout,
                  credentials=smoke.auth(username, token))
        branches.append((path, branch))
        return sha

    def fixture(case):
        branch = f'{label}-{case}'
        optional = case == 'skipped-child'
        child_config = f'''
child:
  when: manual
  allow_failure: {str(optional).lower()}
  tags: [{branch}-child]
  script:
    - test "$CI_PIPELINE_SOURCE" = {downstream_source}
    - echo workflow-rule-variable-verified
    - exit {37 if case == 'failure' else 0}
'''
        if args.cross_project:
            (child_work / '.gitlab-ci.yml').write_text(
                'workflow: {rules: [{if: \'$CI_PIPELINE_SOURCE == "pipeline"\'}]}\n' + child_config)
            downstream_sha = publish(child_work, child_remote, child_scope, branch)

            def target_ready():
                code, record = api(base, token, child_scope + '/repository/branches/' + branch)
                return code == 200 and record['commit']['id'] == downstream_sha

            wait(target_ready, 'target branch did not become visible')
            destination = f"project: {downstream['path_with_namespace']}\n    branch: {branch}"
        else:
            (work / 'child.yml').write_text(child_config)
            destination = 'include: child.yml'
        (work / '.gitlab-ci.yml').write_text(f'''
stages: [trigger, verify]
bridge:
  stage: trigger
  trigger:
    {destination}
    strategy: {args.strategy}
after:
  stage: verify
  tags: [{branch}-after]
  script: echo workflow-rule-variable-verified
''')
        sha = publish(work, remote, scope, branch)
        pipelines = scope + '/pipelines?' + urlencode({'ref': branch, 'sha': sha})
        parent, = wait(lambda: call(pipelines), 'parent pipeline missing')
        parent_path = scope + f"/pipelines/{parent['id']}"
        waiting = 'manual' if args.strategy == 'mirror' else 'running'
        bridge_status = 'failed' if optional else waiting
        child_status = 'skipped' if optional else 'manual'

        def waiting_bridge():
            bridges = call(parent_path + '/trigger_jobs')
            if bridges:
                bridge, = bridges
                child = bridge['downstream_pipeline']
                if bridge['status'] == bridge_status and child and child['status'] == child_status:
                    return bridge
            return None

        bridge = wait(waiting_bridge, 'trigger did not mirror its required manual child')
        child = bridge['downstream_pipeline']
        assert child['sha'] == (downstream_sha if args.cross_project else sha)
        child_path = child_scope + f"/pipelines/{child['id']}"
        if args.cross_project:
            assert child['project_id'] == downstream['id'] and child['ref'] == branch
            assert call(child_path)['source'] == downstream_source
        wait(lambda: call(parent_path)['status'] == bridge_status, 'parent status did not settle')
        after, = call(parent_path + '/jobs')
        assert after['name'] == 'after' and after['status'] == ('skipped' if optional else 'created')
        return branch, parent_path, child_path

    def status(path):
        return call(path)['status']

    def trigger_status(path):
        bridge, = call(path + '/trigger_jobs')
        return bridge['status']

    try:
        for case, expected in (('success', 'success'), ('failure', 'failed')):
            branch, parent, child = fixture(case)
            job, = call(child + '/jobs')
            call(child_scope + f"/jobs/{job['id']}/play", 'POST')
            assert run_job(root, env, base, token, downstream['id'], branch, branch + '-child', args.runner,
                           {'child'}, pipeline_source=downstream_source, expected_status=expected)
            wait(lambda: trigger_status(parent) == expected, f'trigger did not inherit {expected}')
            assert status(child) == expected
            if expected == 'success':
                wait(lambda: call(parent + '/jobs')[0]['status'] == 'pending', 'next stage did not start')
                assert run_job(root, env, base, token, project['id'], branch, branch + '-after', args.runner, {'after'})
            else:
                wait(lambda: call(parent + '/jobs')[0]['status'] == 'skipped', 'next stage ran after a failure')
            wait(lambda: status(parent) == expected, f'parent did not become {expected}')

        cancel_cases = [('cancel-child', False)]
        if not args.cross_project:
            cancel_cases.append(('cancel-parent', True))
        for case, cancel_parent in cancel_cases:
            _, parent, child = fixture(case)
            call((parent if cancel_parent else child) + '/cancel', 'POST')
            wait(lambda: status(child) == 'canceled', 'child was not canceled')
            wait(lambda: trigger_status(parent) == 'canceled' and status(parent) == 'canceled',
                 'parent cancellation did not settle')

        evidence = {'required_manual_child_blocks_next_stage': True, 'runner_success_releases_next_stage': True,
                    'runner_failure_skips_next_stage': True, 'child_cancellation_updates_parent': True}
        if args.cross_project:
            evidence['bridge_links_target_project_and_ref_sha'] = True
        else:
            evidence['parent_cancellation_cascades_to_child'] = True
        if args.strategy == 'depend':
            fixture('skipped-child')
            evidence['skipped_child_fails_dependent_trigger'] = True
        return evidence
    finally:
        for path, branch in branches:
            call(path + '/repository/branches/' + quote(branch, safe=''), 'DELETE', expected=204)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--project', help='Disposable GitLab CE private project')
    parser.add_argument('--strategy', choices=('mirror', 'depend'), default='mirror')
    parser.add_argument('--cross-project', action='store_true', help='Use a separate downstream project')
    parser.add_argument('--upstream', type=Path, help='Pinned CE checkout for the cross-project comparison')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.cross_project and (not args.upstream or git(args.upstream, 'rev-parse', 'HEAD') != PIN):
        parser.error('provide the pinned CE checkout for the cross-project comparison')
    if args.base and not args.project and not args.cross_project:
        parser.error('provide a disposable private CE project')
    with tempfile.TemporaryDirectory(prefix='forge-child-mirror-') as directory:
        root, env = Path(directory), os.environ.copy()
        with server(root, env, args.base) as (base, username, token), ExitStack() as cleanup:
            report = exercise(root, env, base, username, token, args, cleanup)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print(f'PASS: {args.strategy} manual, success, failure and cancellation states')
