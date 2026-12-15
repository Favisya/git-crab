"""Compare on_stop execution through REST and the expiration worker with stock CE."""
import argparse
import json
import re
import shlex
from datetime import datetime, timedelta, timezone
from pathlib import Path
from urllib.parse import urlencode, urlsplit
from uuid import uuid4

from ci_deployments import wait_for
from ci_environment_expiry import invoke_stock_worker, timestamp
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

MARKER = b'stop-job-runner-verified'


def exercise(root, env, base, username, token, args):
    label = 'on-stop-' + uuid4().hex[:8]
    cases = ('normal', 'forced', 'timed')

    def call(path, method='GET', data=None, expected=200, credential=token):
        status, body = api(base, credential, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    project = call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                         'initialize_with_readme': True,
                                         'auto_devops_enabled': False}, 201)
    project_id = project['id']
    scope = f'/projects/{project_id}'
    peer = (env['QA_PEER_TOKEN'] if args.base else
            smoke.run(smoke.BINARY, 'create-user', 'stop-peer', env=env).stdout.decode().strip())
    peer_id = call('/user', credential=peer)['id']
    work = root / 'repo'
    smoke.git(env, 'init', '-b', label, work)
    config = f'default:\n  tags: [{label}]\nstages: [deploy, cleanup]\n'
    for name in cases:
        expiry = '20 seconds' if name == 'timed' else 'never'
        config += f'''
deploy_{name}:
  stage: deploy
  environment:
    name: review/{name}
    auto_stop_in: {expiry}
    on_stop: cleanup_{name}
  script: echo {MARKER.decode()}
cleanup_{name}:
  stage: cleanup
  when: manual
  environment:
    name: review/{name}
    action: stop
  script:
    - test "$CI_ENVIRONMENT_ACTION" = stop
    - test "$GITLAB_USER_LOGIN" = "{username}"
    - echo {MARKER.decode()}
'''
    (work / '.gitlab-ci.yml').write_text(config)
    smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
    smoke.git(env, '-c', 'user.name=Environment QA', '-c', 'user.email=qa@example.invalid',
              'commit', '-m', 'Exercise environment stop hooks', cwd=work)
    remote = base + '/' + project['path_with_namespace'] + '.git'
    pipeline_path = scope + '/pipelines?' + urlencode({'ref': label, 'source': 'push'})

    def jobs():
        pipelines = call(pipeline_path)
        assert len(pipelines) == 1
        rows = call(scope + f"/pipelines/{pipelines[0]['id']}/jobs")
        return {job['name']: job for job in rows}

    try:
        for broken, message in [
            (config.replace('on_stop: cleanup_normal', 'on_stop: missing_cleanup'),
             'on_stop job missing_cleanup is not defined'),
            (config.replace('    action: stop', '    action: verify', 1),
             'on_stop job cleanup_normal needs to have action stop defined'),
            (config.replace('cleanup_normal:\n  stage: cleanup\n  when: manual\n  environment:\n    name: review/normal',
                            'cleanup_normal:\n  stage: cleanup\n  when: manual\n  environment:\n    name: review/wrong'),
             'on_stop job cleanup_normal have different environment name'),
        ]:
            lint = call(scope + '/ci/lint', 'POST', {'content': broken})
            assert not lint['valid'] and any(message in error for error in lint['errors']), lint['errors']
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + label, cwd=work,
                  credentials=smoke.auth(username, token))
        wait_for(lambda: call(pipeline_path), 'deployment pipeline did not publish', timeout=60)
        wait_for(lambda: all(jobs()['deploy_' + name]['status'] == 'pending' for name in cases),
                 'deployment jobs did not become pending', timeout=60)
        run_job(root, env, base, token, project_id, label, label, args.runner,
                {'deploy_' + name for name in cases}, trace_marker=MARKER, settle_timeout=15)
        prefix = scope + '/environments'
        environments = {row['name'].rsplit('/', 1)[-1]: row for row in call(prefix)}
        assert set(environments) == set(cases)
        live_ids = {name: f"{prefix}/{row['id']}" for name, row in environments.items()}
        wait_for(lambda: all(jobs()['cleanup_' + name]['status'] == 'manual' for name in cases),
                 'cleanup jobs did not become manual', timeout=60)
        normal = live_ids['normal']
        call(normal, 'PUT', {'auto_stop_setting': 'with_action'})
        call(normal + '/stop', 'POST', expected=404, credential=peer)
        call(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 20}, 201)
        call(normal + '/stop', 'POST', expected=403, credential=peer)
        call(scope + f'/members/{peer_id}', 'PUT', {'access_level': 30})
        protected = scope + '/protected_branches'
        call(protected, 'POST', {'name': label, 'push_access_level': 40, 'merge_access_level': 40}, 201)
        call(normal + '/stop', 'POST', expected=403, credential=peer)
        call(protected + '/' + label, 'DELETE', expected=204)
        assert call(normal + '/stop', 'POST', credential=peer)['state'] == 'stopping'
        assert call(normal + '/stop', 'POST', credential=peer)['state'] == 'stopping'
        wait_for(lambda: jobs()['cleanup_normal']['status'] == 'pending', 'REST stop did not queue the job')

        forced = live_ids['forced']
        assert call(forced + '/stop?force=true', 'POST')['state'] == 'stopped'
        assert jobs()['cleanup_forced']['status'] == 'manual'
        assert call(forced)['auto_stop_at'] is None

        timed = live_ids['timed']
        if args.base:
            before = call(timed)
            invoke_stock_worker(args.ce_container, project_id, before['id'], timestamp(before['auto_stop_at']))
        wait_for(lambda: call(timed)['state'] == 'stopping', 'expiry did not wait for its stop job', timeout=65)
        wait_for(lambda: jobs()['cleanup_timed']['status'] == 'pending', 'expiry did not queue its stop job')

        for _ in range(2):
            run_job(root, env, base, token, project_id, label, label, args.runner, trace_marker=MARKER, settle_timeout=15)
        for name in ('normal', 'timed'):
            wait_for(lambda: call(live_ids[name])['state'] == 'stopped', f'{name} stop job did not finish')
            result = call(live_ids[name])
            assert result['auto_stop_at'] is None and result['last_deployment']['status'] == 'success'
            job = jobs()['cleanup_' + name]
            assert job['status'] == 'success' and job['user']['username'] == username
        assert jobs()['cleanup_forced']['status'] == 'manual'

        # A deployment retry reopens the same environment and retains the original pipeline.
        previous_cleanup = jobs()['cleanup_normal']['id']
        deployment = call(scope + f"/jobs/{jobs()['deploy_normal']['id']}/retry", 'POST', expected=201)
        wait_for(lambda: jobs()['deploy_normal']['id'] == deployment['id'] and
                 jobs()['deploy_normal']['status'] == 'pending', 'deployment retry did not queue')
        run_job(root, env, base, token, project_id, label, label, args.runner, trace_marker=MARKER, settle_timeout=15)
        wait_for(lambda: call(normal)['state'] == 'available', 'deployment retry did not reopen the environment')
        assert call(normal + '/stop', 'POST')['state'] == 'stopping'
        wait_for(lambda: jobs()['cleanup_normal']['id'] != previous_cleanup and
                 jobs()['cleanup_normal']['status'] == 'pending', 'terminal cleanup did not retry')
        run_job(root, env, base, token, project_id, label, label, args.runner, trace_marker=MARKER, settle_timeout=15)
        wait_for(lambda: call(normal)['state'] == 'stopped', 'retried cleanup did not stop the environment')

        result = {
            'lint_rejects_undefined_mismatched_or_non_stop_job': True,
            'rest_stop_queues_action_and_preserves_pipeline_actor': True,
            'with_action_and_repeated_stop_do_not_queue_duplicate': True,
            'force_stops_without_executing_cleanup': True,
            'expiration_queues_action_and_runner_finishes_it': True,
            'reporter_and_private_outsider_denied': True,
            'developer_cannot_queue_stop_job_on_maintainer_only_ref': True,
            'same_pipeline_redeployment_retries_completed_cleanup': True,
        }
        if args.job_token:
            result['runner_job_token'] = exercise_job_tokens(
                root, env, base, username, token, project, work, remote, label, args, call,
            )
        return result
    finally:
        if args.base:
            call(scope, 'DELETE', expected=202)


def exercise_job_tokens(root, env, base, username, token, source, work, remote, label, args, call):
    commands = [
        '''probe() {
  status=$(curl --silent --show-error --noproxy '*' --output /dev/null --write-out '%{http_code}' \
    --request "$2" --header "JOB-TOKEN: $CI_JOB_TOKEN" --header 'Content-Type: application/json' \
    --data "$4" "$CI_API_V4_URL$3")
  printf 'stop-qa-token-%s=%s\\n' "$1" "$status"
}''',
    ]
    deadline = (datetime.now(timezone.utc) - timedelta(weeks=2)).date().isoformat()
    ref = label + '-token'
    expected, created, scopes = {}, [], {}

    def add_project(suffix, visibility='private'):
        project = call('/projects', 'POST', {
            'name': f'{label}-{suffix}', 'visibility': visibility, 'initialize_with_readme': True,
            'auto_devops_enabled': False,
        }, 201)
        created.append(f"/projects/{project['id']}")
        return project

    try:
        unlisted = add_project('unlisted')
        allowed = add_project('allowed')
        public = add_project('public', 'public')
        internal = add_project('internal', 'internal')
        call(f"/projects/{allowed['id']}/job_token_scope/allowlist", 'POST',
             {'target_project_id': source['id']}, 201)
        for kind, project in [('same', source), ('unlisted', unlisted), ('allowed', allowed),
                              ('public', public), ('internal', internal)]:
            scope = f"/projects/{project['id']}"
            scopes[kind] = scope
            envs = scope + '/environments'
            active = call(envs, 'POST', {'name': 'token-stop'}, 201)['id']
            stopped = call(envs, 'POST', {'name': 'token-delete'}, 201)['id']
            call(f'{envs}/{stopped}/stop', 'POST')
            branch = call(scope + '/repository/branches/' + project['default_branch'])
            operations = [
                ('list', 'GET', envs, {}, 200),
                ('detail', 'GET', f'{envs}/{active}', {}, 200),
                ('create', 'POST', envs, {'name': 'token-created'}, 201),
                ('update', 'PUT', f'{envs}/{active}', {'description': 'Runner token'}, 200),
                ('stop', 'POST', f'{envs}/{active}/stop', {}, 200),
                ('stale', 'POST', envs + '/stop_stale?before=' + deadline, {}, 200),
                ('delete', 'DELETE', f'{envs}/{stopped}', {}, 204),
                ('deploy-create', 'POST', scope + '/deployments', {
                    'environment': 'token-deployment', 'ref': branch['name'], 'sha': branch['commit']['id'],
                    'status': 'success', 'tag': False,
                }, 201),
                ('deploy-list', 'GET', scope + '/deployments?environment=token-deployment', {}, 200),
            ]
            for operation, method, uri, data, status in operations:
                name = f'{kind}-{operation}'
                commands.append(shlex.join(['probe', name, method, uri, json.dumps(data)]))
                denied = kind == 'unlisted' or (kind in ('public', 'internal') and method != 'GET')
                expected[name] = 403 if denied else status
            commands.append(f'''status=$(curl --silent --show-error --noproxy '*' --output /dev/null \
  --write-out '%{{http_code}}' --get --data-urlencode "job_token=$CI_JOB_TOKEN" "$CI_API_V4_URL{envs}")
printf 'stop-qa-token-{kind}-query-list=%s\\n' "$status"''')
            expected[f'{kind}-query-list'] = 403 if kind == 'unlisted' else 200

        marker = b'stop-qa-token-finished'
        commands.append('echo ' + marker.decode())
        (work / '.gitlab-ci.yml').write_text(json.dumps({'check_job_token': {'tags': [ref], 'script': commands}}))
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Environment QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Exercise environment and deployment Runner token scopes', cwd=work)
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + ref, cwd=work,
                  credentials=smoke.auth(username, token))
        pipelines = scopes['same'] + '/pipelines?' + urlencode({'ref': ref, 'source': 'push'})
        pipeline, = wait_for(lambda: call(pipelines), 'job token pipeline did not publish', timeout=60)
        jobs = scopes['same'] + f"/pipelines/{pipeline['id']}/jobs"
        wait_for(lambda: any(job['status'] == 'pending' for job in call(jobs)),
                 'job token fixture did not become pending', timeout=60)
        run_job(root, env, base, token, source['id'], ref, ref, args.runner,
                {'check_job_token'}, trace_marker=marker, settle_timeout=20)
        job, = call(jobs)
        status, trace = smoke.api(base, f"/api/v4{scopes['same']}/jobs/{job['id']}/trace", 'Bearer ' + token)
        assert status == 200
        observed = {name.decode(): int(status) for name, status in
                    re.findall(rb'stop-qa-token-([a-z-]+)=([0-9]{3})', trace)}
        assert observed == expected, observed
        for kind in ('same', 'allowed'):
            deployments = call(scopes[kind] + '/deployments?environment=token-deployment')
            assert len(deployments) == 1 and deployments[0]['status'] == 'success', deployments
        for kind in ('unlisted', 'public', 'internal'):
            assert call(scopes[kind] + '/deployments?environment=token-deployment') == []
        return observed
    finally:
        if args.base:
            for project in reversed(created):
                call(project, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--ce-container', help='local stock CE container to run the original auto-stop worker')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--job-token', action='store_true', help='include the Runner job token scope matrix')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.base and (not args.ce_container or urlsplit(args.base).hostname != '127.0.0.1'):
        parser.error('stock CE must be a local test instance with --ce-container')
    if git(args.upstream, 'rev-parse', 'HEAD') != PIN:
        raise SystemExit('Expected the pinned GitLab FOSS checkout')
    with disposable_server(args.base, prefix='ci-environment-stop-jobs-') as (root, env, base, username, token):
        report = exercise(root, env, base, username, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: matching stop-job validation, scheduling, permissions and execution')
