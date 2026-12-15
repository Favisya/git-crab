"""Exercise the local official Docker Runner against a disposable protected queue."""

import argparse
from contextlib import ExitStack
import hashlib
import json
from pathlib import Path
import re
import subprocess
from uuid import uuid4

from runner_docker import cleanup_job, docker, wait_for
from run import PIN, api, disposable_server, git, smoke

IMAGE = 'gcr.io/distroless/base-debian12@sha256:23f77acf6d1b00a5d63ed914c2afa1e1a64eb473388be5eed8b8937b08266af8'
HELPER = 'gitlab/gitlab-runner-helper@sha256:e94b4704b3bc1263e6d7fe9700a9d040bed8cd4e78276ef3c0c66988add55d62'


def exercise(args, root, env, base, user, token):
    def call(path, method='GET', payload=None, expected=200):
        code, result = api(base, token, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    with ExitStack() as cleanup:
        label = 'docker-controls-' + uuid4().hex[:8]
        state = {'name': label, 'visibility': 'private', 'initialize_with_readme': True,
                 'default_branch': 'main', 'auto_devops_enabled': False,
                 'ci_pipeline_variables_minimum_override_role': 'maintainer'}
        if args.base:
            state['shared_runners_enabled'] = False
        project = call('/projects', 'POST', state, 201)
        scope = '/projects/' + str(project['id'])
        cleanup.callback(call, scope, 'DELETE', expected=202)
        runner_settings = {
            'runner_type': 'project_type', 'project_id': project['id'],
            'tag_list': [label], 'run_untagged': False,
        }
        runner_settings['access_level'] = 'ref_protected'
        runner = call('/user/runners', 'POST', runner_settings, 201)
        runner_route = '/runners/' + str(runner['id'])
        cleanup.callback(call, runner_route, 'DELETE', expected=204)
        runner_env = {'HOME': str(root), 'PATH': env['PATH'], 'LANG': 'C.UTF-8', 'CI_SERVER_URL': base,
                      'CI_SERVER_TOKEN': runner['token'], 'CONFIG_FILE': str(root / 'config.toml')}

        def start(*command, log):
            output = cleanup.enter_context((root / log).open('w+'))
            proc = subprocess.Popen([args.runner, *command], cwd=root, env=runner_env,
                                    stdout=output, stderr=subprocess.STDOUT)
            def stop():
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=15)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()
            cleanup.callback(stop)
            return proc, output

        def result(proc, log, timeout=150):
            code = proc.wait(timeout=timeout)
            log.seek(0)
            output = log.read().replace(runner['token'], '[redacted]').replace(token, '[redacted]')
            output = re.sub(r'(?i)(?:gl(?:rt|cbt|pat)-|(?:token|runner)=)[^\s\x22]+', '[redacted]', output)
            assert code == 0, (code, output[-3500:])
            return output

        result(*start('register', '--non-interactive', '--executor', 'docker', '--name', label,
                      '--docker-host', args.docker_host, '--docker-image', IMAGE, '--docker-helper-image', HELPER,
                      '--docker-pull-policy', 'never', '--docker-allowed-pull-policies', 'never',
                      '--docker-network-mode', 'host', '--docker-disable-cache', log='register.log'))
        del runner_env['CI_SERVER_TOKEN']
        remote = base + '/' + project['path_with_namespace'] + '.git'
        work = root / 'client'
        credentials = smoke.auth(user, token)
        smoke.git(env, 'clone', remote, work, credentials=credentials)
        config = {
            'workflow': {'rules': [{'if': '$CI_PIPELINE_SOURCE == "api"'}]},
            'stages': ['build', 'verify'],
            'default': {'image': {'name': IMAGE, 'entrypoint': [''], 'pull_policy': 'never'}},
        }
        def fixture(name, modes, script, tags, **settings):
            config[name] = {'stage': 'build', 'script': script, 'tags': tags,
                            'rules': [{'if': f'$QA_DOCKER_MODE == "{mode}"'} for mode in modes]} | settings
        fixture('proof', ['selection'], [
            'test "$(id -u)" = 65532', 'test "$CI_COMMIT_REF_PROTECTED" = true',
            'test -f README.md', 'echo official-docker-protected-checkout',
        ], [label])
        fixture('wrong-tag', ['selection'], ['echo wrong-tag-should-not-run'], [label, label + '-wrong'])
        fixture('untagged', ['selection'], ['echo untagged-should-not-run'], [])
        # The deadline precedes the next periodic trace upload, but the final upload must retain stdout.
        fixture('timeout', ['timeout'], [
            "printf 'official-docker-%s-started\\n' timeout", 'test "$CI_JOB_TIMEOUT" = 55',
            'sleep 80', 'echo forbidden-late-timeout-marker',
        ], [label], timeout='55 seconds')
        fixture('cancel', ['cancel'], [
            'touch /tmp/forge-docker-cancel-ready', 'echo official-docker-cancel-started',
            'sleep 75', 'echo forbidden-late-cancel-marker',
        ], [label], timeout='100 seconds')
        fixture('following', ['timeout', 'cancel'], ['echo should-not-run'], [label], stage='verify')
        (work / '.gitlab-ci.yml').write_text(json.dumps(config))
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Runner QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Verify Docker runner controls', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        cleanup.callback(cleanup_job, args, sha)
        smoke.git(env, 'push', 'origin', 'HEAD:refs/heads/main', 'HEAD:refs/heads/unprotected',
                  cwd=work, credentials=credentials)
        if not call(scope + '/repository/branches/main')['protected']:
            protected = call(scope + '/protected_branches', 'POST', {
                'name': 'main', 'push_access_level': 40, 'merge_access_level': 40,
            }, 201)
            assert protected['name'] == 'main'
        assert call(scope + '/repository/branches/main')['protected']
        assert not call(scope + '/repository/branches/unprotected')['protected']

        def pipelines(ref, mode):
            pipeline = call(scope + '/pipeline', 'POST', {'ref': ref, 'variables': [
                {'key': 'QA_DOCKER_MODE', 'value': mode},
            ]}, 201)
            assert pipeline['sha'] == sha and pipeline['ref'] == ref
            path = scope + '/pipelines/' + str(pipeline['id'])
            def jobs():
                return {job['name']: job for job in call(path + '/jobs')}
            wait_for(jobs, 'no pipeline jobs')
            return path, jobs

        def job_path(job):
            return scope + '/jobs/' + str(job['id'])

        def trace(job):
            code, data = smoke.api(base, '/api/v4' + job_path(job) + '/trace', 'Bearer ' + token)
            assert code in (200, 404) and runner['token'].encode() not in data
            return data if code == 200 else b''

        def check_manager(job):
            assert job['runner']['id'] == runner['id'] and job['runner_manager']['version'] == '19.6.0'
            assert job['commit']['id'] == sha
            assert b'Using Docker executor' in trace(job)
            assert b'Checking out ' + sha[:8].encode() in trace(job)

        def run(log, wait=30):
            return start('run-single', '-r', label, '--max-builds', '1', '--wait-timeout', str(wait), log=log)

        _, other = pipelines('unprotected', 'selection')
        selected_path, selected = pipelines('main', 'selection')
        assert set(selected()) == {'proof', 'wrong-tag', 'untagged'}
        result(*run('selection.log'))
        accepted = wait_for(lambda: selected()['proof'] if selected()['proof']['status'] == 'success' else None,
                            'protected checkout did not succeed')
        check_manager(accepted)
        assert b'official-docker-protected-checkout' in trace(accepted)
        result(*run('no-more-eligible.log', wait=5), timeout=80)
        ineligible = {'protected': {name: job['status'] for name, job in selected().items() if name != 'proof'},
                      'unprotected': {name: job['status'] for name, job in other().items()}}
        assert ineligible == {'protected': {'wrong-tag': 'pending', 'untagged': 'pending'},
                              'unprotected': {'proof': 'pending', 'wrong-tag': 'pending', 'untagged': 'pending'}}, ineligible
        assert all(job['runner'] is None for name, job in selected().items() if name != 'proof')
        assert all(job['runner'] is None for job in other().values())
        call(selected_path + '/cancel', 'POST')

        timeout_path, timed = pipelines('main', 'timeout')
        result(*run('timeout.log'))
        wait_for(lambda: call(timeout_path)['status'] == 'failed', 'Docker timeout pipeline did not fail')
        timeout_jobs = timed()
        timeout_job = timeout_jobs['timeout']
        assert timeout_job['status'] == 'failed' and timeout_job['failure_reason'] == 'job_execution_timeout', timeout_job['failure_reason']
        assert timeout_jobs['following']['status'] == 'skipped'
        check_manager(timeout_job)

        def timeout_stdout():
            data = trace(timeout_job)
            return data if b'official-docker-timeout-started' in data else None

        initial_trace = trace(timeout_job)
        timeout_trace = wait_for(timeout_stdout, 'Docker timeout stdout missing from final trace '
                                 f'(duration={timeout_job.get("duration")}, initial bytes={len(initial_trace)})',
                                 timeout=15)
        assert b'forbidden-late-timeout-marker' not in timeout_trace

        canceled_path, canceled = pipelines('main', 'cancel')
        proc, log = run('cancel.log')
        cancel_job = canceled()['cancel']

        def cancellation_script_started():
            containers = docker(args, 'container', 'ls', '--quiet', '--filter',
                                f'label=com.gitlab.gitlab-runner.job.id={cancel_job["id"]}', '--filter',
                                f'label=com.gitlab.gitlab-runner.job.sha={sha}').split()
            return any(subprocess.run(['docker', '--host', args.docker_host, 'exec', item, '/busybox/sh', '-c',
                                       'test -f /tmp/forge-docker-cancel-ready'], capture_output=True,
                                      timeout=4).returncode == 0 for item in containers)

        wait_for(cancellation_script_started, 'Docker running job did not create its container-local marker', 60)
        cancel = call(job_path(cancel_job) + '/cancel', 'POST', expected=201)
        result(proc, log)
        wait_for(lambda: call(canceled_path)['status'] == 'canceled', 'Docker cancel did not settle')
        cancel_jobs = canceled()
        assert cancel_jobs['cancel']['status'] == 'canceled' and cancel_jobs['following']['status'] == 'skipped'
        check_manager(cancel_jobs['cancel'])
        assert b'forbidden-late-cancel-marker' not in trace(cancel_jobs['cancel'])
        return {'docker_executor': True, 'helper': HELPER, 'image': IMAGE,
                'protected_checkout': True, 'ineligible': ineligible,
                'timeout': {'pipeline': 'failed', 'job': 'failed', 'reason': timeout_job['failure_reason'],
                            'following': 'skipped', 'limit_seconds': 55},
                'cancel': {'requested': cancel['status'], 'pipeline': 'canceled', 'job': 'canceled', 'following': 'skipped'}}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable local GitLab CE with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--docker-host', default='unix:///var/run/docker.sock')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if not args.docker_host.startswith('unix://'):
        parser.error('the checkout URL requires local Docker')
    args.runner = args.runner.resolve()
    version = subprocess.check_output([args.runner, '--version'], text=True, timeout=15)
    assert re.search(r'^Version:\s+19\.6\.0$', version, re.MULTILINE), 'expected GitLab Runner 19.6.0'
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    docker(args, 'image', 'inspect', IMAGE, HELPER)
    with disposable_server(args.base, prefix='docker-controls-') as (root, env, base, user, token):
        report = exercise(args, root, env, base, user, token)
    if args.base:
        report['instance'] = {'stock_ce': PIN}
    else:
        with open(smoke.BINARY, 'rb') as binary:
            report['instance'] = {'forge_sha256': hashlib.file_digest(binary, 'sha256').hexdigest()}
    args.output.write_text(json.dumps(report, indent=2, sort_keys=True) + '\n')
    print('PASS: protected Docker queue, checkout, timeout and cancellation')
