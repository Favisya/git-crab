"""Compare project build_timeout settings through REST and the official Runner."""

import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke


def exercise(args, root, env, base, owner, token):
    label = 'project-timeout-' + uuid4().hex[:8]

    def call(path, method='GET', body=None, status=200, credential=token):
        observed, payload = api(base, credential, path, method, body)
        assert observed == status, (method, path, observed, status)
        return payload

    with ExitStack() as cleanup:
        options = {'visibility': 'private', 'auto_devops_enabled': False,
                   'initialize_with_readme': True, 'default_branch': 'main'}

        def create(kind, extra, status):
            project = call('/projects', 'POST', options | {'name': label + '-' + kind} | extra, status)
            if project:
                cleanup.callback(call, f"/projects/{project['id']}", 'DELETE', status=202)
            return project

        create('below-minimum', {'build_timeout': 599}, 400)
        create('at-maximum', {'build_timeout': 2629746}, 400)
        create('null', {'build_timeout': None}, 400)
        projects = {600: create('configured', {'build_timeout': 600}, 201),
                    3600: create('default', {}, 201)}
        for seconds, project in projects.items():
            assert project['build_timeout'] == seconds
            assert call(f"/projects/{project['id']}")['build_timeout'] == seconds
        configured = projects[600]
        scope = f"/projects/{configured['id']}"
        for value, status in [(599, 400), (2629746, 400), (None, 422)]:
            call(scope, 'PUT', {'build_timeout': value}, status)
            assert call(scope)['build_timeout'] == 600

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
        assert 'build_timeout' not in call(scope, credential=peer_token)
        call(scope, 'PUT', {'build_timeout': 1200}, 403, credential=peer_token)
        call(scope, 'PUT', {'build_timeout': 599}, 403, credential=peer_token)
        call(scope + f"/members/{peer['id']}", 'PUT', {'access_level': 40})
        assert call(scope, credential=peer_token)['build_timeout'] == 600

        work = root / 'checkout'
        smoke.git(env, 'init', '-b', 'main', work)

        def run(project, branch, expected, job_timeout=None, runner_cap=None):
            project_id = project['id']
            path = f'/projects/{project_id}'
            tag = f'{label}-{branch}'
            marker = f'controlled-timeout-seconds={expected}'
            job = {'tags': [tag], 'script': [f'test "$CI_JOB_TIMEOUT" = {expected}',
                                             'echo "controlled-timeout-seconds=$CI_JOB_TIMEOUT"']}
            if job_timeout:
                job['timeout'] = job_timeout
            (work / '.gitlab-ci.yml').write_text(json.dumps({branch: job}))
            smoke.git(env, 'add', '.', cwd=work)
            smoke.git(env, '-c', 'user.name=Runner QA', '-c', 'user.email=qa@example.test',
                      'commit', '-m', f'Configure {branch} project timeout fixture', cwd=work)
            sha = git(work, 'rev-parse', 'HEAD')
            remote = base + '/' + project['path_with_namespace'] + '.git'
            smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + branch, cwd=work,
                      credentials=smoke.auth(owner, token))

            def prepared():
                rows = call(path + f'/pipelines?sha={sha}')
                return rows[0] if rows and rows[0]['status'] not in ('created', 'preparing') else None

            pipeline = wait_for(prepared, 'Git push did not create the project timeout fixture pipeline')
            assert pipeline['status'] == 'pending', pipeline['status']
            run_job(root, env, base, token, project_id, branch, tag, args.runner, {branch},
                    trace_marker=marker.encode(), pipeline_source='push',
                    runner_options={'maximum_timeout': runner_cap} if runner_cap else None)
            pipeline_path = path + f"/pipelines/{pipeline['id']}"
            wait_for(lambda: call(pipeline_path)['status'] == 'success',
                     'Runner did not complete the project timeout fixture pipeline')
            if not args.base:
                job_record, = call(pipeline_path + '/jobs')
                deadline = smoke.run('psql', '-XqAt', env['DATABASE_URL'], '-c',
                                     'SELECT extract(epoch FROM deadline_at - started_at)::integer '
                                     f"FROM ci_jobs WHERE id={int(job_record['id'])}", env=env).stdout.strip()
                assert deadline == str(expected).encode(), (branch, deadline)
            return expected

        timeouts = {'default_project': run(projects[3600], 'default-project', 3600),
                    'configured_minimum': run(configured, 'configured-minimum', 600)}
        changed = call(scope, 'PUT', {'build_timeout': 1200}, credential=peer_token)
        assert changed['build_timeout'] == 1200 and call(scope)['build_timeout'] == 1200
        timeouts.update(
            project_updated=run(configured, 'project-updated', 1200),
            explicit_timeout=run(configured, 'explicit-timeout', 1800, job_timeout='30 minutes'),
            runner_caps_project=run(configured, 'runner-caps-project', 900, runner_cap=900),
            runner_caps_explicit=run(configured, 'runner-caps-explicit', 900, job_timeout='30 minutes', runner_cap=900),
        )
        return {'official_runner_ci_job_timeout_seconds': timeouts,
                'rest_default_created_and_updated_seconds': [3600, 600, 1200],
                'rest_rejects_out_of_range_and_null': True, 'developer_cannot_read_or_update': True,
                'maintainer_can_read_and_update': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--upstream', required=True, type=Path)
    parser.add_argument('--runner', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    args.runner = args.runner.resolve()
    with disposable_server(args.base, prefix='forge-project-timeout-') as (root, env, base, owner, token):
        report = exercise(args, root, env, base, owner, token)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
