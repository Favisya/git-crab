"""Compare project Runner maximum_timeout through REST and CI execution."""

import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke
from runner_execution import claim_job


def exercise(args, root, env, base, owner, token):
    label = 'runner-timeout-' + uuid4().hex[:8]
    shell_tag = label + '-shell'

    def call(path, method='GET', body=None, status=200, credential=token):
        observed, payload = api(base, credential, path, method, body)
        assert observed == status, (method, path, observed, status)
        return payload

    with ExitStack() as cleanup:
        project = call('/projects', 'POST', {
            'name': label, 'visibility': 'private', 'initialize_with_readme': True,
            'default_branch': 'main', 'auto_devops_enabled': False,
        }, 201)
        project_id = int(project['id'])
        scope = f'/projects/{project_id}'
        cleanup.callback(call, scope, 'DELETE', status=202)
        options = {'runner_type': 'project_type', 'project_id': project_id,
                   'tag_list': [label], 'run_untagged': False}
        call('/user/runners', 'POST', options | {'maximum_timeout': 599}, 400)
        runner = call('/user/runners', 'POST', options | {'maximum_timeout': 900}, 201)
        route = f"/runners/{runner['id']}"
        cleanup.callback(call, route, 'DELETE', status=204)
        created = call(route)
        assert created['maximum_timeout'] == 900 and 'token' not in created, created.keys()
        call(route, 'PUT', {'maximum_timeout': 599}, 400)
        call(route, 'PUT', {}, 400)
        assert call(route)['maximum_timeout'] == 900

        peer_name = label + '-peer'
        if args.base:
            peer = call('/users', 'POST', {
                'name': peer_name, 'username': peer_name, 'email': peer_name + '@example.test',
                'force_random_password': True, 'skip_confirmation': True,
            }, 201)
            cleanup.callback(call, f"/users/{peer['id']}?hard_delete=true", 'DELETE', status=204)
            peer_token = call(f"/users/{peer['id']}/personal_access_tokens", 'POST',
                              {'name': label, 'scopes': ['api']}, 201)['token']
            cleanup.callback(call, '/user', status=401, credential=peer_token)
            cleanup.callback(call, '/personal_access_tokens/self', 'DELETE', status=204, credential=peer_token)
        else:
            peer_token = smoke.run(smoke.BINARY, 'create-user', peer_name, env=env).stdout.decode().strip()
            peer = call('/user', credential=peer_token)
        call(scope + '/members', 'POST', {'user_id': peer['id'], 'access_level': 30}, 201)
        call(route, status=403, credential=peer_token)
        call(route, 'PUT', {'maximum_timeout': 600}, 403, credential=peer_token)
        call(route, 'PUT', {'maximum_timeout': 599}, 403, credential=peer_token)
        call(scope + f"/members/{peer['id']}", 'PUT', {'access_level': 40})
        assert call(route, credential=peer_token)['maximum_timeout'] == 900

        work = root / 'checkout'
        smoke.git(env, 'init', '-b', 'main', work)
        remote = base + '/' + project['path_with_namespace'] + '.git'

        def push(branch, job):
            (work / '.gitlab-ci.yml').write_text(json.dumps({branch: job}))
            smoke.git(env, 'add', '.', cwd=work)
            smoke.git(env, '-c', 'user.name=Runner QA', '-c', 'user.email=qa@example.test',
                      'commit', '-m', f'Configure {branch} Runner fixture', cwd=work)
            sha = git(work, 'rev-parse', 'HEAD')
            smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + branch, cwd=work,
                      credentials=smoke.auth(owner, token))

            def prepared():
                rows = call(scope + f'/pipelines?sha={sha}')
                return rows[0] if rows and rows[0]['status'] not in ('created', 'preparing') else None

            pipeline = wait_for(prepared, 'Git push did not create the Runner cap fixture pipeline')
            assert pipeline['status'] == 'pending', pipeline['status']
            return sha, pipeline['id']

        manager = 's_' + uuid4().hex[:12]

        def check_claim(branch, expected, timeout=None):
            job = {'tags': [label], 'script': 'echo project Runner', 'after_script': 'echo after script'}
            if timeout:
                job['timeout'] = timeout
            sha, pipeline = push(branch, job)

            assignment = claim_job(base, runner['token'], manager)
            assert assignment['git_info']['sha'] == sha and assignment['job_info']['name'] == branch
            steps = {step['name']: step['timeout'] for step in assignment['steps']}
            assert assignment['runner_info']['timeout'] == expected, (branch, assignment['runner_info']['timeout'])
            assert steps == {'script': expected, 'after_script': expected}, (branch, steps)
            if not args.base:
                deadline = smoke.run(
                    'psql', '-XqAt', env['DATABASE_URL'], '-c',
                    'SELECT extract(epoch FROM deadline_at - started_at)::integer '
                    f"FROM ci_jobs WHERE id={int(assignment['id'])}", env=env,
                ).stdout.strip()
                assert deadline == str(expected).encode(), (branch, deadline)
            status, _ = smoke.api(base, f"/api/v4/jobs/{assignment['id']}", None, 'PUT', {
                'token': assignment['token'], 'state': 'success',
            })
            assert status in (200, 201, 202), status
            wait_for(lambda: call(scope + f'/pipelines/{pipeline}')['status'] == 'success',
                     'assigned cap fixture job did not complete')
            return expected

        assignments = {
            'shorter_job': check_claim('shorter-job', 720, '12 minutes'),
            'longer_job': check_claim('longer-job', 900, '30 minutes'),
            'default_job': check_claim('default-job', 900),
        }
        changed = call(route, 'PUT', {'maximum_timeout': 1200}, credential=peer_token)
        assert changed['maximum_timeout'] == 1200 and call(route)['maximum_timeout'] == 1200
        assignments['after_update'] = check_claim('after-update', 1200, '30 minutes')
        cleared = call(route, 'PUT', {'maximum_timeout': None}, credential=peer_token)
        assert cleared['maximum_timeout'] is None and call(route)['maximum_timeout'] is None
        assignments['after_clear'] = check_claim('after-clear', 1800, '30 minutes')

        push('shell', {
            'tags': [shell_tag], 'timeout': '30 minutes',
            'script': ['test "$CI_JOB_TIMEOUT" = 600', 'echo "runner-timeout-seconds=$CI_JOB_TIMEOUT"'],
        })
        run_job(root, env, base, token, project_id, 'shell', shell_tag, args.runner, {'shell'},
                trace_marker=b'runner-timeout-seconds=600', pipeline_source='push',
                runner_options={'maximum_timeout': 600})
        return {'assignment_and_step_timeouts_seconds': assignments, 'rest_create_and_read_cap_seconds': 900,
                'invalid_minimum_and_empty_update_rejected': True, 'developer_cannot_read_or_update': True,
                'maintainer_can_read_update_and_clear': True, 'official_runner_job_environment_timeout_seconds': 600}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--upstream', required=True, type=Path)
    parser.add_argument('--runner', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    args.runner = args.runner.resolve()
    with disposable_server(args.base, prefix='forge-runner-timeout-') as (root, env, base, owner, token):
        result = exercise(args, root, env, base, owner, token)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
