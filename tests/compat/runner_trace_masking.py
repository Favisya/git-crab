"""Verify Runner masking, log truncation, and trace access while a job runs."""

import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import secrets
import subprocess
from uuid import uuid4

from ci_deployments import wait_for
from run import PIN, api, disposable_server, git, smoke

TAG = 'trace-mask-worker'


def exercise(root, env, base, actor, token, reporter, runner):
    owner_auth = 'Bearer ' + token
    reporter_auth = 'Bearer ' + reporter

    def call(path, method='GET', payload=None, expected=200):
        code, result = api(base, token, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    with ExitStack() as cleanup:
        project = call('/projects', 'POST', {
            'name': 'trace-mask-' + uuid4().hex[:8], 'visibility': 'private',
            'auto_devops_enabled': False, 'default_branch': 'main',
        }, 201)
        scope = f"/projects/{project['id']}"
        cleanup.callback(call, scope, 'DELETE', expected=202)
        masked, masked_file = secrets.token_hex(18), secrets.token_hex(18)
        for key, value, kind in [('MASKED_SAMPLE', masked, 'env_var'),
                                 ('MASKED_FILE', masked_file, 'file')]:
            call(scope + '/variables', 'POST', {
                'key': key, 'value': value, 'masked': True, 'raw': True, 'variable_type': kind,
            }, 201)

        work = root / 'checkout'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(json.dumps({
            'inspect': {'tags': [TAG], 'script': r'''
printf 'mask-atomic=%s\n' "$MASKED_SAMPLE"
prefix=${MASKED_SAMPLE%????????}
suffix=${MASKED_SAMPLE#"$prefix"}
printf 'mask-split=%s' "$prefix"
sleep 0.1
printf '%s\n' "$suffix"
printf 'mask-file=%s\n' "$(cat "$MASKED_FILE")"
printf 'ordinary-output=visible\n'
sleep 12
head -c 65536 /dev/zero | tr '\000' x
printf '\ntrace-after-limit\n'
'''.strip()},
        }))
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        dated = env | dict.fromkeys(('GIT_AUTHOR_DATE', 'GIT_COMMITTER_DATE'), '2026-12-06T00:00:00Z')
        smoke.git(dated, '-c', 'user.name=Runner QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Trace masking fixture', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  'HEAD:refs/heads/main', cwd=work, credentials=smoke.auth(actor, token))
        pipeline, = wait_for(lambda: call(scope + '/pipelines?sha=' + sha), 'pipeline was not created')
        job, = wait_for(lambda: call(scope + f"/pipelines/{pipeline['id']}/jobs"), 'job was not seeded')
        job_path = scope + f"/jobs/{job['id']}"
        trace_path = '/api/v4' + job_path + '/trace'
        assert smoke.api(base, trace_path, reporter_auth)[0] == 404
        code, peer = api(base, reporter, '/user')
        assert code == 200
        member = {'user_id': peer['id'], 'access_level': 20}
        call(scope + '/members', 'POST', member, 201)

        registration = call('/user/runners', 'POST', {
            'runner_type': 'project_type', 'project_id': project['id'],
            'tag_list': [TAG], 'run_untagged': False,
        }, 201)
        cleanup.callback(call, f"/runners/{registration['id']}", 'DELETE', expected=204)
        runner_env = {'PATH': env['PATH'], 'LANG': 'C.UTF-8', 'HOME': str(root),
                      'CONFIG_FILE': str(root / 'runner.toml'), 'CI_SERVER_URL': base,
                      'RUNNER_BUILDS_DIR': str(root / 'builds'), 'RUNNER_CACHE_DIR': str(root / 'cache')}
        registered = subprocess.run([runner, 'register', '--non-interactive', '--executor', 'shell',
                                     '--name', TAG, '--output-limit', '8'],
                                    env=runner_env | {'CI_SERVER_TOKEN': registration['token']}, cwd=root,
                                    capture_output=True, timeout=30)
        assert registered.returncode == 0, ('register', registered.returncode)

        def masked_trace(credential):
            code, trace = smoke.api(base, trace_path, credential)
            assert code == 200, code
            assert masked.encode() not in trace and masked_file.encode() not in trace, 'synthetic secret in trace'
            return trace

        with smoke.process([runner, 'run-single', '-r', TAG, '--max-builds', '1', '--wait-timeout', '20'],
                           runner_env, root / 'runner.log') as process:
            live = wait_for(lambda: masked_trace(reporter_auth) if call(job_path)['status'] == 'running' else None,
                            'reporter did not read a running job trace')
            assert live
            call(scope + '/members/' + str(peer['id']), 'DELETE', expected=204)
            assert smoke.api(base, trace_path, reporter_auth)[0] == 404
            assert process.wait(timeout=40) == 0
        wait_for(lambda: call(job_path)['status'] == 'success', 'truncated trace prevented completion')
        trace = masked_trace(owner_auth)
        for marker in (b'mask-atomic=[MASKED]', b'mask-split=[MASKED]', b'mask-file=[MASKED]',
                       b'ordinary-output=visible', b"log exceeded limit of 8192 bytes"):
            assert marker in trace, (marker, len(trace))
        assert b'\ntrace-after-limit\n' not in trace and len(trace) < 9 * 1024, len(trace)
        assert smoke.api(base, trace_path, reporter_auth)[0] == 404
        call(scope + '/members', 'POST', member, 201)
        assert masked_trace(reporter_auth) == trace
        return {'upstream': PIN, 'git_commit': sha, 'masked_value_and_file': True,
                'mask_continues_across_split_stdout': True, 'runner_log_limit_bytes': 8192,
                'job_succeeds_after_runner_truncation': True, 'live_read_after_reporter_grant': True,
                'trace_hidden_at_revoke': True, 'restored_reader_gets_same_trace_bytes': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable pinned GitLab CE with QA_USERNAME, QA_TOKEN and QA_REPORTER_TOKEN')
    parser.add_argument('--upstream', required=True, type=Path)
    parser.add_argument('--runner', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='f34mask-') as (root, env, base, actor, token):
        if args.base:
            code, version = api(base, token, '/version')
            assert code == 200 and version['version'] == '19.6.2' and PIN.startswith(version['revision'])
            reporter = os.environ['QA_REPORTER_TOKEN']
        else:
            reporter = smoke.run(smoke.BINARY, 'create-user', 'trace-reader', env=env).stdout.decode().strip()
        result = exercise(root, env, base, actor, token, reporter, args.runner.resolve())
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
