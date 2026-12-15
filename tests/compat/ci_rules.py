"""Check workflow and job rules with a real Git push and the CE v4 pipeline API."""
import argparse
import json
from pathlib import Path
import subprocess
import time
import uuid
from urllib.parse import quote, urlencode

from run import api, disposable_server, smoke


def run_job(root, env, base, token, project_id, branch, label, runner, expected=None,
            trace_marker=b'workflow-rule-variable-verified', pipeline_source=None,
            expected_status='success', settle_timeout=0, runner_options=None):
    code, info = api(base, token, '/user/runners', 'POST', {
        'runner_type': 'project_type', 'project_id': project_id, 'tag_list': [label],
        'run_untagged': False,
    } | (runner_options or {}))
    assert code == 201, code
    runner_env = {'PATH': env['PATH'], 'LANG': 'C.UTF-8', 'HOME': str(root),
                  'CONFIG_FILE': str(root / f"runner-{info['id']}.toml"), 'CI_SERVER_URL': base,
                  'RUNNER_BUILDS_DIR': str(root / 'builds'), 'RUNNER_CACHE_DIR': str(root / 'cache')}

    def invoke(*arguments, registration=False):
        secret = {'CI_SERVER_TOKEN': info['token']} if registration else {}
        result = subprocess.run([runner, *arguments], env=runner_env | secret, cwd=root,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=100)
        assert result.returncode == 0, (arguments[0], result.returncode)

    try:
        invoke('register', '--non-interactive', '--executor', 'shell', '--name', 'ci-rules-qa', registration=True)
        invoke('run-single', '-r', 'ci-rules-qa', '--max-builds', str(len(expected) if expected else 1), '--wait-timeout', '20')
        project = f'/projects/{project_id}'
        query = {'ref': branch}
        if pipeline_source:
            query['source'] = pipeline_source
        deadline = time.monotonic() + settle_timeout
        while True:
            code, pipelines = api(base, token, project + '/pipelines?' + urlencode(query))
            assert code == 200
            completed = set()
            for pipeline in pipelines:
                code, jobs = api(base, token, project + f"/pipelines/{pipeline['id']}/jobs")
                assert code == 200
                for item in jobs:
                    if item['status'] != expected_status:
                        continue
                    if trace_marker is None:
                        completed.add(item['name'])
                    else:
                        code, trace = smoke.api(base, '/api/v4' + project + f"/jobs/{item['id']}/trace", 'Bearer ' + token)
                        if code == 200 and trace_marker in trace:
                            completed.add(item['name'])
            if completed and (expected is None or completed == expected):
                return True
            assert time.monotonic() < deadline, f'official Runner completed {sorted(completed)}'
            time.sleep(.3)
    finally:
        code, _ = api(base, token, f"/runners/{info['id']}", 'DELETE')
        assert code == 204, code


def exercise(root, env, base, username, token, existing, runner):
    prefix = 'ci-rules-' + uuid.uuid4().hex[:8]
    if existing:
        code, project = api(base, token, '/projects/' + quote(existing, safe=''))
        assert code == 200, code
    else:
        code, project = api(base, token, '/projects', 'POST', {
            'name': prefix, 'visibility': 'private', 'default_branch': 'main', 'auto_devops_enabled': False,
        })
        assert code == 201, code
    target = f"/projects/{project['id']}"
    remote = base + '/' + project['path_with_namespace'] + '.git'
    auth = smoke.auth(username, token)
    work = root / 'repo'
    smoke.git(env, 'init', '-b', 'main', work)
    config = f'''
default:
  tags: [{prefix}]
variables:
  MODE: original
workflow:
  rules:
    - if: '$CI_COMMIT_BRANCH =~ /-blocked$/'
      when: never
    - if: '$CI_PIPELINE_SOURCE == "api" || ($CI_PIPELINE_SOURCE == "push" && $CI_COMMIT_BRANCH)'
      variables:
        MODE: reviewed
    - when: never
ordinary:
  script:
    - test "$MODE" = reviewed
    - echo workflow-rule-variable-verified
push_only:
  rules:
    - if: '!($CI_FIXTURE_UNDEFINED =~ /^$/)'
      when: never
    - if: >-
        !($CI_COMMIT_TAG || $MODE != "reviewed") &&
        $CI_PIPELINE_SOURCE == "push" &&
        !($CI_FIXTURE_UNDEFINED !~ /^$/)
    - when: never
  script:
    - test "$MODE" = reviewed
    - echo workflow-rule-variable-verified
api_manual:
  rules:
    - if: '$MODE == "reviewed" && $CI_PIPELINE_SOURCE == "api"'
      when: manual
  script: echo manual
optional:
  rules:
    - if: '$CI_COMMIT_BRANCH != null && $MODE != "original"'
      when: manual
      allow_failure: true
  script: echo optional
'''
    (work / '.gitlab-ci.yml').write_text(config)
    smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
    smoke.git(env, '-c', 'user.name=CI QA', '-c', 'user.email=qa@example.test',
              'commit', '-m', 'Add CI workflow and job rules fixture', cwd=work)
    sha = smoke.git(env, 'rev-parse', 'HEAD', cwd=work).stdout.decode().strip()
    active, blocked, tag = prefix + '-active', prefix + '-blocked', prefix + '-tag'
    smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + active, 'HEAD:refs/heads/' + blocked,
              'HEAD:refs/tags/' + tag, cwd=work, credentials=auth)

    def pipelines(ref, source='push'):
        code, rows = api(base, token, target + '/pipelines?' + urlencode({'ref': ref, 'source': source}))
        assert code == 200, code
        return rows

    def jobs(ref, source, expected):
        end = time.monotonic() + 30
        while time.monotonic() < end:
            rows = pipelines(ref, source)
            if rows:
                pipeline, = rows
                assert pipeline['sha'] == sha
                code, found = api(base, token, target + f"/pipelines/{pipeline['id']}/jobs")
                assert code == 200, code
                actual = {row['name']: [row['status'], row['allow_failure']] for row in found}
                if actual == expected:
                    return actual
            time.sleep(.25)
        raise AssertionError(f'Unexpected jobs for {source}: {actual if rows else rows}')

    report = {'push': jobs(active, 'push', {'ordinary': ['pending', False], 'push_only': ['pending', False],
                                          'optional': ['manual', True]})}
    status, pipeline = api(base, token, target + '/pipeline', 'POST', {'ref': active})
    assert status == 201 and pipeline['sha'] == sha, status
    report['api'] = jobs(active, 'api', {'ordinary': ['pending', False], 'api_manual': ['manual', False],
                                        'optional': ['manual', True]})
    status, _ = api(base, token, target + '/pipeline', 'POST', {'ref': blocked})
    assert status == 400 and pipelines(blocked, 'api') == [], status
    end = time.monotonic() + 6
    while time.monotonic() < end:
        assert pipelines(blocked) == [] and pipelines(tag) == []
        time.sleep(.25)
    report.update(blocked_branch_has_no_pipeline=True, blocked_api_status=status, nonmatching_tag_has_no_pipeline=True)
    code, lint = api(base, token, target + '/ci/lint', 'POST', {'content': config})
    assert code == 200 and lint['valid'], (code, lint)
    lint_input = {'content': config, 'include_jobs': True, 'dry_run': True}
    code, lint = api(base, token, target + '/ci/lint', 'POST', lint_input | {'ref': active})
    assert code == 200 and lint['valid'], (code, lint)
    assert {job['name'] for job in lint['jobs']} == set(report['push']), lint['jobs']
    code, lint = api(base, token, target + '/ci/lint', 'POST', lint_input | {'ref': blocked})
    assert code == 200 and not lint['valid'] and lint['errors'] and not lint['jobs'], (code, lint)
    report['lint_simulates_branch_rules'] = True
    bad = config.replace('$MODE != "original"', '$MODE = "original"')
    code, lint = api(base, token, target + '/ci/lint', 'POST', {'content': bad})
    assert code == 200 and not lint['valid'] and lint['errors'], (code, lint)
    report['lint_validates_rule_syntax'] = True
    if runner:
        report['official_runner_received_workflow_variable'] = run_job(
            root, env, base, token, project['id'], active, prefix, runner)
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='A disposable CE instance with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--project', help='Pre-existing private test project on that CE')
    parser.add_argument('--output', type=Path)
    parser.add_argument('--runner', type=Path, help='Run a selected job with the official GitLab Runner binary')
    args = parser.parse_args()
    with disposable_server(args.base, prefix='ci-rules-') as (root, env, base, username, token):
        report = exercise(root, env, base, username, token, args.project, args.runner)
    if args.output:
        args.output.write_text(json.dumps(report, indent=2, sort_keys=True) + '\n')
    print('PASS: workflow rules, source and ref tests, rule variables, manual jobs and lint')
