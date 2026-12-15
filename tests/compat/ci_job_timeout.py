"""Compare explicit job timeouts on CE and Forge through the official Runner."""

import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from shlex import quote
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke
from runner_execution import claim_job


def exercise(args, root, env, base, owner, token):
    label = 'job-timeout-' + uuid4().hex[:8]
    assignment_tag = label + '-assignment'
    shell_tag = label + '-shell'

    def call(path, method='GET', body=None, status=200):
        observed, payload = api(base, token, path, method, body)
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
        runner = call('/user/runners', 'POST', {
            'runner_type': 'project_type', 'project_id': project_id,
            'tag_list': [assignment_tag], 'run_untagged': False,
        }, 201)
        cleanup.callback(call, f"/runners/{runner['id']}", 'DELETE', status=204)

        work = root / 'checkout'
        smoke.git(env, 'init', '-b', 'main', work)
        remote = base + '/' + project['path_with_namespace'] + '.git'

        def push(branch, config):
            (work / '.gitlab-ci.yml').write_text(json.dumps(config))
            smoke.git(env, 'add', '.', cwd=work)
            smoke.git(env, '-c', 'user.name=Runner QA', '-c', 'user.email=qa@example.test',
                      'commit', '-m', f'Configure timeout for {branch}', cwd=work)
            sha = git(work, 'rev-parse', 'HEAD')
            smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + branch, cwd=work,
                      credentials=smoke.auth(owner, token))

            def pipeline():
                records = call(scope + f'/pipelines?sha={sha}')
                return records[0] if records and records[0]['status'] not in ('created', 'preparing') else None

            item = wait_for(pipeline, 'push did not create a timeout fixture pipeline')
            assert item['status'] == 'pending', ('valid timeout configuration', item['status'])
            return item['id'], sha

        timeout_config = {'probe': {
            'tags': [assignment_tag], 'timeout': '1 minute 30 seconds',
            'script': 'echo claimed timeout fixture', 'after_script': 'echo after timeout fixture',
        }}
        _, sha = push('assignment', timeout_config)
        manager = 's_' + uuid4().hex[:12]

        def check_timeout(job):
            assert job['job_info']['name'] == 'probe' and job['git_info']['sha'] == sha
            fields = {step['name']: step['timeout'] for step in job['steps']}
            assert job['runner_info']['timeout'] == 90 and fields == {'script': 90, 'after_script': 90}, fields
            if not args.base:
                deadline = smoke.run(
                    'psql', '-XqAt', env['DATABASE_URL'], '-c',
                    'SELECT extract(epoch FROM deadline_at - started_at)::integer '
                    f"FROM ci_jobs WHERE id={int(job['id'])}",
                    env=env,
                ).stdout.strip()
                assert deadline == b'90', deadline

        def finish(job, state):
            status, _ = smoke.api(base, f"/api/v4/jobs/{job['id']}", None, 'PUT', {
                'token': job['token'], 'state': state,
            })
            assert status in (200, 201, 202), status

        first = claim_job(base, runner['token'], manager)
        check_timeout(first)
        finish(first, 'failed')
        wait_for(lambda: call(scope + f"/jobs/{first['id']}")['status'] == 'failed',
                 'protocol attempt did not fail')
        retry = call(scope + f"/jobs/{first['id']}/retry", 'POST', status=201)
        retried = claim_job(base, runner['token'], manager)
        assert retried['id'] == retry['id'] and retried['id'] != first['id']
        check_timeout(retried)
        finish(retried, 'success')

        started, late = root / 'started', root / 'after-timeout'
        pipeline, sha = push('shell', {
            'stages': ['build', 'verify'],
            'timed': {
                'tags': [shell_tag], 'stage': 'build', 'timeout': '8 seconds',
                'script': [f'touch {quote(str(started))}', 'sleep 14', f'touch {quote(str(late))}'],
            },
            'following': {'tags': [shell_tag], 'stage': 'verify', 'script': 'echo should be skipped'},
        })
        run_job(root, env, base, token, project_id, 'shell', shell_tag, args.runner, {'timed'},
                trace_marker=None, pipeline_source='push', expected_status='failed', settle_timeout=40)
        path = scope + f'/pipelines/{pipeline}'
        wait_for(lambda: call(path)['status'] == 'failed', 'timed-out job did not fail its pipeline')
        jobs = {job['name']: job for job in call(path + '/jobs')}
        timed = jobs['timed']
        assert timed['status'] == 'failed' and timed['commit']['id'] == sha
        assert jobs['following']['status'] == 'skipped'
        assert started.is_file() and not late.exists()
        return {
            'runner_and_script_step_timeout_seconds': {'runner': 90, 'script': 90, 'after_script': 90},
            'retriable_attempt_retains_explicit_timeout': True,
            'official_runner_stopped_running_shell_job': True,
            'timed_job_failure_reason': timed['failure_reason'],
            'pipeline_failed_and_next_stage_skipped': True,
        }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--upstream', required=True, type=Path)
    parser.add_argument('--runner', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    args.runner = args.runner.resolve()
    with disposable_server(args.base, prefix='forge-ci-job-timeout-') as (root, env, base, owner, token):
        result = exercise(args, root, env, base, owner, token)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
