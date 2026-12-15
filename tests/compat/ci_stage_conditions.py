"""Compare reserved stages and stage/DAG run conditions with the official Runner."""

import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import subprocess
from uuid import uuid4

from ci_deployments import wait_for
from run import PIN, api, disposable_server, git, smoke


TAG = 'forge-when-stage-control'
CONFIG = f'''\
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
stages: [.post, build, report, .pre]
default:
  tags: [{TAG}]
pre:
  stage: .pre
  script: echo ran-pre
build:
  stage: build
  tags: [{TAG}, build]
  rules:
    - if: '$QA_MODE == "allowed"'
      allow_failure: true
    - when: on_success
  script:
    - echo ran-build
    - if test "$QA_MODE" != success; then exit 7; fi
ordinary:
  stage: report
  script: echo ran-ordinary
rule_always:
  stage: report
  rules: [{{when: always}}]
  script: echo ran-rule_always
rule_failure:
  stage: report
  rules: [{{when: on_failure}}]
  script: echo ran-rule_failure
dag_always:
  stage: .post
  when: always
  needs: [build, ordinary]
  script: echo ran-dag_always
dag_failure:
  stage: report
  when: on_failure
  needs: [build]
  script: echo ran-dag_failure
post_always:
  stage: .post
  when: always
  script: echo ran-post_always
post_failure:
  stage: .post
  when: on_failure
  script: echo ran-post_failure
post_independent:
  stage: .post
  when: always
  needs: []
  script: echo ran-post_independent
'''
EDGES_ONLY = '''\
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
pre: {stage: .pre, script: echo pre}
post: {stage: .post, script: echo post}
'''


def exercise(root, env, base, user, token, runner):
    def call(path, method='GET', payload=None, expected=200):
        code, result = api(base, token, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    with ExitStack() as cleanup:
        project = call('/projects', 'POST', {
            'name': 'stage-conditions-' + uuid4().hex[:8], 'visibility': 'private',
            'default_branch': 'main', 'auto_devops_enabled': False,
            'ci_pipeline_variables_minimum_override_role': 'maintainer',
        }, 201)
        scope = f"/projects/{project['id']}"
        cleanup.callback(call, scope, 'DELETE', expected=202)
        work = root / 'source'
        smoke.git(env, 'init', '-b', 'main', work)
        identity = env | {'GIT_AUTHOR_DATE': '2026-01-15T12:00:00Z', 'GIT_COMMITTER_DATE': '2026-01-15T12:00:00Z'}
        remote = base + '/' + project['path_with_namespace'] + '.git'

        def push(branch, config):
            (work / '.gitlab-ci.yml').write_text(config)
            smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
            smoke.git(identity, '-c', 'user.name=CI QA', '-c', 'user.email=ci@example.invalid',
                      'commit', '-m', 'Stage conditions ' + branch, cwd=work)
            smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + branch, cwd=work, credentials=smoke.auth(user, token))
            wait_for(lambda: api(base, token, scope + '/repository/branches/' + branch)[0] == 200,
                     'stage fixture branch was not visible')
            return git(work, 'rev-parse', 'HEAD')

        sha = push('main', CONFIG)

        def registered(name, tags):
            row = call('/user/runners', 'POST', {'runner_type': 'project_type', 'project_id': project['id'],
                       'tag_list': tags, 'run_untagged': False}, 201)
            cleanup.callback(call, f"/runners/{row['id']}", 'DELETE', expected=204)
            runner_env = {'PATH': env['PATH'], 'HOME': str(root), 'LANG': 'C.UTF-8', 'CI_SERVER_URL': base,
                          'CONFIG_FILE': str(root / f'{name}.toml'), 'RUNNER_BUILDS_DIR': str(root / 'builds'),
                          'RUNNER_CACHE_DIR': str(root / 'cache')}
            smoke.run(runner, 'register', '--non-interactive', '--executor', 'shell', '--name', name,
                      env=runner_env | {'CI_SERVER_TOKEN': row['token']}, cwd=root)

            def invoke(count):
                result = subprocess.run([runner, 'run-single', '-r', name, '--max-builds', str(count),
                                         '--wait-timeout', '5'], env=runner_env, cwd=root,
                                        capture_output=True, timeout=100)
                assert result.returncode == 0, (name, result.returncode)

            return invoke

        run_report = registered('report-when', [TAG])
        run_build = registered('build-when', [TAG, 'build'])
        expected = {
            'success': ('success', 'success', {'ordinary', 'rule_always', 'dag_always', 'post_always'}),
            'allowed': ('failed', 'success', {'ordinary', 'rule_always', 'dag_always', 'post_always'}),
            'hard': ('failed', 'failed', {'rule_always', 'rule_failure', 'dag_always', 'dag_failure',
                                         'post_always', 'post_failure'}),
            'cancel': ('canceled', 'canceled', {'dag_always'}),
        }
        results = {}
        for case, (build_status, pipeline_status, reports) in expected.items():
            pipeline = call(scope + '/pipeline', 'POST', {'ref': 'main', 'variables': [
                {'key': 'QA_MODE', 'value': case},
            ]}, 201)
            assert pipeline['sha'] == sha and pipeline['source'] == 'api'
            path = scope + f"/pipelines/{pipeline['id']}"

            def jobs():
                return {job['name']: job for job in call(path + '/jobs')}

            def ready():
                queued = {name for name, row in jobs().items() if row['status'] == 'pending'}
                return queued == {'pre', 'post_independent'}

            wait_for(ready, 'implicit pre and empty-needs post were not the first jobs')
            run_report(2)
            wait_for(lambda: jobs()['build']['status'] == 'pending', 'build did not wait for pre')
            if case == 'cancel':
                call(scope + f"/jobs/{jobs()['build']['id']}/cancel", 'POST', expected=201)
            else:
                run_build(1)
            wait_for(lambda: jobs()['rule_always']['status'] != 'created', 'report conditions did not settle')
            assert call(path)['status'] == 'running', case
            terminal = {'success', 'failed', 'canceled', 'skipped'}
            for _ in range(5):
                if all(row['status'] in terminal for row in jobs().values()):
                    break
                run_report(len(reports))
            seen = jobs()
            assert seen['build']['status'] == build_status, case
            assert {name for name, row in seen.items() if row['status'] == 'success'} == (
                reports | {'pre', 'post_independent'} | ({'build'} if case == 'success' else set())
            ), (case, {name: job['status'] for name, job in seen.items()})
            assert all(row['status'] in {'success', 'skipped'} for name, row in seen.items() if name != 'build'), case
            wait_for(lambda: call(path)['status'] == pipeline_status, 'unexpected final pipeline status')
            results[case] = {'pipeline': pipeline_status, 'jobs': {name: row['status'] for name, row in sorted(seen.items())}}

        push('edges-only', EDGES_ONLY)
        status, response = smoke.api(base, '/api/v4' + scope + '/pipeline', 'Bearer ' + token,
                                     'POST', {'ref': 'edges-only'})
        assert status == 400, status
        rejection = json.loads(response)
        assert rejection == {
            'message': {'base': ['The resulting pipeline would have been empty. Review the rules configuration.']},
        }, rejection
        assert call(scope + '/pipelines?ref=edges-only') == []
        return {'sha': sha, 'cases': results, 'edge_only_rejection': rejection}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable local GitLab CE with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-stage-') as (root, env, base, user, token):
        report = exercise(root, env, base, user, token, args.runner.resolve())
    args.output.write_text(json.dumps(report, indent=2, sort_keys=True) + '\n')
    print('PASS: CI edge stages, stage/DAG run conditions, allowed failure and cancellation')
