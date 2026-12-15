"""Compare environment timers and automatic stopping with stock GitLab CE."""
import argparse
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import subprocess
import time
from urllib.parse import urlencode, urlsplit
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

MARKER = b'environment-timer-runner-verified'


def timestamp(value):
    return datetime.fromisoformat(value) if value else None


def invoke_stock_worker(container, project, environment, deadline):
    end = time.monotonic() + 35
    while datetime.now(timezone.utc) < deadline + timedelta(milliseconds=500):
        assert time.monotonic() < end
        time.sleep(.25)
    # The stock cron runs hourly. Invoke the untouched worker for this single
    # test environment after it is actually due.
    code = (f'e=Environment.find({int(environment)}); '
            f'abort unless e.project_id=={int(project)} && e.auto_stop_at.past?; '
            f'Environments::AutoStopWorker.new.perform({int(environment)})')
    subprocess.run(['docker', 'exec', container, '/opt/gitlab/bin/gitlab-rails', 'runner', code],
                   check=True, timeout=75, stdout=subprocess.PIPE)


def exercise(root, env, base, username, token, args):
    label = 'review-expiry-' + uuid4().hex[:8]

    def call(path, method='GET', data=None, expected=200):
        status, body = api(base, token, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    project = call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                         'auto_devops_enabled': False}, 201)
    project_id = project['id']
    scope = f'/projects/{project_id}'
    work = root / 'repo'
    smoke.git(env, 'init', '-b', label, work)
    (work / '.gitlab-ci.yml').write_text(f'''
default:
  tags: [{label}]
variables:
  QA_LIFETIME: '2 minutes'
stages: [deploy, verify, use, clear, expire]
deploy:
  stage: deploy
  environment:
    name: review/lifetime
    auto_stop_in: $QA_LIFETIME
  script: echo {MARKER.decode()}
verify:
  stage: verify
  environment:
    name: review/lifetime
    action: verify
    auto_stop_in: 20 minutes
  script: echo {MARKER.decode()}
access:
  stage: use
  environment:
    name: review/lifetime
    action: access
  script: echo {MARKER.decode()}
clear:
  stage: clear
  environment:
    name: review/lifetime
    action: prepare
    auto_stop_in: never
  script: echo {MARKER.decode()}
expire:
  stage: expire
  environment:
    name: review/ephemeral
    auto_stop_in: 12 seconds
  script: echo {MARKER.decode()}
''')
    smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
    smoke.git(env, '-c', 'user.name=Environment QA', '-c', 'user.email=ci@example.invalid',
              'commit', '-m', 'Exercise deploy and environment timers', cwd=work)
    remote = base + '/' + project['path_with_namespace'] + '.git'

    def environment(name):
        matches = call(scope + '/environments?' + urlencode({'name': name}))
        return matches[0] if matches else None

    def run_stage(name):
        run_job(root, env, base, token, project_id, label, label, args.runner, trace_marker=MARKER)
        pipes = call(scope + '/pipelines?' + urlencode({'source': 'push', 'ref': label}))
        assert len(pipes) == 1
        jobs = call(scope + f"/pipelines/{pipes[0]['id']}/jobs")
        job, = [job for job in jobs if job['name'] == name]
        assert job['status'] == 'success', (name, job['status'])
        status, trace = smoke.api(base, '/api/v4' + scope + f"/jobs/{job['id']}/trace", 'Bearer ' + token)
        assert status == 200 and MARKER in trace
        return timestamp(job['finished_at'])

    def timer(name, job_end, seconds):
        def matches():
            row = environment(name)
            date = timestamp(row['auto_stop_at']) if row else None
            if date is None:
                return None
            actual = (date - job_end).total_seconds()
            return row if abs(actual - seconds) <= 8 else None

        return wait_for(matches, f'{name} timer should be {seconds} seconds from the job finish')

    try:
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + label, cwd=work,
                  credentials=smoke.auth(username, token))
        lifetime = 'review/lifetime'
        created = wait_for(lambda: environment(lifetime), 'environment not created by the pipeline')
        initial = timestamp(created['auto_stop_at'])
        assert created['state'] == 'available' and initial
        assert abs((initial - timestamp(created['created_at'])).total_seconds() - 120) < 3
        timer(lifetime, run_stage('deploy'), 120)
        timer(lifetime, run_stage('verify'), 1200)
        timer(lifetime, run_stage('access'), 120)
        run_stage('clear')
        wait_for(lambda: environment(lifetime)['auto_stop_at'] is None,
                 'auto_stop_in: never must clear the timer')

        ephemeral = 'review/ephemeral'
        finished = run_stage('expire')
        short_lived = timer(ephemeral, finished, 12)
        deadline = timestamp(short_lived['auto_stop_at'])
        environment_id = short_lived['id']
        if args.base:
            invoke_stock_worker(args.ce_container, project_id, environment_id, deadline)

        stopped = wait_for(lambda: environment(ephemeral)['state'] == 'stopped',
                           'expired environment must stop', timeout=60)
        assert stopped and environment(ephemeral)['auto_stop_at'] is None
        result = call(scope + f'/environments/{environment_id}')
        assert result['last_deployment']['status'] == 'success'
        assert environment(lifetime)['state'] == 'available' and environment(lifetime)['auto_stop_at'] is None
        return {
            'expanded_initial_timer_and_deploy_refresh_match': True,
            'verify_explicit_duration_match': True,
            'access_inherits_duration_of_last_successful_deployment': True,
            'never_clears_timer': True,
            'due_environment_stops_and_preserves_last_deployment': True,
        }
    finally:
        if args.base:
            call(scope, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--ce-container', help='local stock CE container to run the original auto-stop worker')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.base and (not args.ce_container or urlsplit(args.base).hostname != '127.0.0.1'):
        parser.error('stock CE must be a local test instance with --ce-container')
    if git(args.upstream, 'rev-parse', 'HEAD') != PIN:
        raise SystemExit('Expected the pinned GitLab FOSS checkout')
    with disposable_server(args.base, prefix='ci-environment-expiry-') as (root, env, base, username, token):
        report = exercise(root, env, base, username, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: environment timers and expired environment stopping')
