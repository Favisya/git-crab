"""Compare conditional job failures and retry outcomes with the official Runner."""

import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, disposable_server, git, smoke


CHECK_TAG = 'ci-conditional-exit-check'
AFTER_TAG = 'ci-conditional-exit-after'
CONFIG = f'''\
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
stages: [check, verify]
conditional:
  stage: check
  tags: [{CHECK_TAG}]
  allow_failure:
    exit_codes: [3, 5]
  script:
    - echo "exit-code-probe=$QA_EXIT_CODE"
    - exit "$QA_EXIT_CODE"
successor:
  stage: verify
  tags: [{AFTER_TAG}]
  needs: [conditional]
  script: echo permitted-failure-releases-successor
'''


def exercise(root, env, base, user, token, runner, stock):
    def call(path, method='GET', payload=None, expected=200):
        code, result = api(base, token, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    with ExitStack() as cleanup:
        project = call('/projects', 'POST', {
            'name': 'conditional-exit-' + uuid4().hex[:8], 'visibility': 'private',
            'default_branch': 'main', 'auto_devops_enabled': False,
        }, 201)
        scope = f"/projects/{project['id']}"
        cleanup.callback(call, scope, 'DELETE', expected=202)
        work = root / 'source'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(CONFIG)
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env | {'GIT_AUTHOR_DATE': '2026-01-15T12:00:00Z', 'GIT_COMMITTER_DATE': '2026-01-15T12:00:00Z'},
                  '-c', 'user.name=CI QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Verify conditional failure and retry', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', cwd=work, credentials=smoke.auth(user, token))
        wait_for(lambda: api(base, token, scope + '/repository/branches/main')[0] == 200,
                 'main was not visible')
        variables = scope + '/variables'
        call(variables, 'POST', {'key': 'QA_EXIT_CODE', 'value': '3'}, 201)
        pipeline = call(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
        assert pipeline['sha'] == sha and pipeline['source'] == 'api'
        path = scope + f"/pipelines/{pipeline['id']}"

        def jobs(include_retried=False):
            return call(path + '/jobs' + ('?include_retried=true' if include_retried else ''))

        def current(name):
            return next(row for row in jobs() if row['name'] == name)

        def check_runner(code):
            assert run_job(root, env, base, token, project['id'], 'main', CHECK_TAG, runner, {'conditional'},
                           trace_marker=f'exit-code-probe={code}'.encode(), pipeline_source='api',
                           expected_status='failed', settle_timeout=30)

        initial = current('conditional')
        assert initial['allow_failure'] is False
        check_runner(3)
        assert (current('conditional')['status'], current('conditional')['allow_failure']) == ('failed', True)
        assert run_job(root, env, base, token, project['id'], 'main', AFTER_TAG, runner, {'successor'},
                       trace_marker=b'permitted-failure-releases-successor', pipeline_source='api', settle_timeout=30)
        wait_for(lambda: call(path)['status'] == 'success', 'the allowed failure stopped its pipeline')

        call(variables + '/QA_EXIT_CODE', 'PUT', {'value': '7'})
        retry = call(scope + f"/jobs/{initial['id']}/retry", 'POST', expected=201)
        assert retry['id'] != initial['id']
        wait_for(lambda: current('conditional')['id'] == retry['id'], 'retry did not replace the original job')
        # CE 19.6.2 carries the allowance from the original failure over to its retry.
        assert current('conditional')['allow_failure'] is stock
        check_runner(7)
        retry_status = 'success' if stock else 'failed'
        wait_for(lambda: call(path)['status'] == retry_status, 'unexpected retry pipeline status')
        attempts = {row['id']: row['allow_failure'] for row in jobs(True) if row['name'] == 'conditional'}
        assert attempts == {initial['id']: True, retry['id']: stock}, attempts

        fresh = call(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
        fresh_path = scope + f"/pipelines/{fresh['id']}"
        check_runner(7)
        wait_for(lambda: call(fresh_path)['status'] == 'failed', 'the fresh unmatched exit did not fail')
        fresh_jobs = {job['name']: (job['status'], job['allow_failure']) for job in call(fresh_path + '/jobs')}
        assert fresh_jobs == {'conditional': ('failed', False), 'successor': ('skipped', False)}, fresh_jobs
        return {'source': 'api', 'sha': sha, 'allowed_exit_code': 3, 'unmatched_exit_code': 7,
                'first_pipeline_status': 'success', 'retried_pipeline_status': retry_status,
                'fresh_unmatched_pipeline_status': 'failed', 'successor_ran_after_allowed_failure': True,
                'retry_inherited_previous_allowance': stock}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable local GitLab CE with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-exit-') as (root, env, base, user, token):
        result = exercise(root, env, base, user, token, args.runner.resolve(), bool(args.base))
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
    print('PASS: Runner exit codes, conditional failure, successor and independent retry status')
