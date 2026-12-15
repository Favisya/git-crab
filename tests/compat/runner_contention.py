"""Exercise two live official Shell Runner processes on a disposable project."""

import argparse
from contextlib import ExitStack
import io
import json
from pathlib import Path
import re
from shlex import quote
import subprocess
from urllib.parse import urlencode
from uuid import uuid4
import zipfile

from ci_deployments import wait_for
from run import PIN, api, disposable_server, smoke
from runner_restart import marker_count


def runner_process(root, env, base, binary, name, credential, cleanup):
    root.mkdir(mode=0o700)
    config = root / 'config.toml'
    config.write_text('concurrent = 1\ncheck_interval = 1\n')
    system = 'r_' + uuid4().hex[:12]
    (root / '.runner_system_id').write_text(system + '\n')
    runner_env = {'PATH': env['PATH'], 'HOME': str(root), 'LANG': 'C.UTF-8',
                  'CI_SERVER_URL': base, 'CONFIG_FILE': str(config),
                  'RUNNER_BUILDS_DIR': str(root / 'builds'), 'RUNNER_CACHE_DIR': str(root / 'cache')}
    registered = subprocess.run([binary, 'register', '--non-interactive', '--executor', 'shell', '--name', name],
                                env=runner_env | {'CI_SERVER_TOKEN': credential}, cwd=root,
                                capture_output=True, timeout=35)
    assert registered.returncode == 0, (name, 'register', registered.returncode)
    verified = subprocess.run([binary, 'verify'], env=runner_env, cwd=root, capture_output=True, timeout=35)
    assert verified.returncode == 0, (name, 'verify', verified.returncode)
    log = root / 'worker.log'
    proc = cleanup.enter_context(smoke.process([binary, 'run', '--working-directory', root], runner_env, log))
    return proc, system, log


def exercise(root, env, base, token, args):
    def call(path, method='GET', payload=None, expected=200):
        code, result = api(base, token, path, method, payload)
        codes = (expected,) if isinstance(expected, int) else expected
        assert code in codes, (method, path, code, expected)
        return result

    def verify(credential, system, expected):
        code, raw = smoke.api(base, '/api/v4/runners/verify', None, 'POST', {
            'token': credential, 'system_id': system,
        })
        assert code == expected, ('runner token exchange', code, expected)
        return json.loads(raw) if code == 200 else None

    project = {'name': 'runner-workers-' + uuid4().hex[:8], 'initialize_with_readme': True,
               'visibility': 'private', 'auto_devops_enabled': False}
    if args.base:
        project['shared_runners_enabled'] = False
    project = call('/projects', 'POST', project, 201)
    scope = f'/projects/{project["id"]}'
    default_branch = project['default_branch']

    with ExitStack() as cleanup:
        cleanup.callback(call, scope, 'DELETE', expected=202)
        if not call(f'{scope}/repository/branches/{default_branch}')['protected']:
            call(f'{scope}/protected_branches', 'POST', {
                'name': default_branch, 'push_access_level': 40, 'merge_access_level': 40,
            }, (201, 409))
        wait_for(lambda: call(f'{scope}/repository/branches/{default_branch}')['protected'],
                 'default branch protection was not installed')
        call(f'{scope}/repository/branches', 'POST', {'branch': 'unprotected', 'ref': default_branch}, 201)
        assert not call(f'{scope}/repository/branches/unprotected')['protected']

        options = {'runner_type': 'project_type', 'project_id': project['id']}
        first = call('/user/runners', 'POST', options | {'tag_list': ['common', 'first']}, 201)
        first_path = f'/runners/{first["id"]}'
        first_revoked = False

        def remove_first():
            if not first_revoked:
                call(first_path, 'DELETE', expected=204)

        cleanup.callback(remove_first)
        assert call(first_path)['run_untagged'] is True
        edited = call(first_path, 'PUT', {'run_untagged': False, 'tag_list': 'common, first, common'})
        assert edited['tag_list'] == ['common', 'first'] and not edited['run_untagged']
        call(first_path, 'PUT', {'tag_list': []}, 400)
        call(first_path, 'PUT', {'access_level': 'unknown'}, 400)
        call(first_path, 'PUT', {'active': True, 'paused': True}, 400)
        second = call('/user/runners', 'POST', options | {
            'tag_list': ['common', 'second'], 'access_level': 'ref_protected', 'run_untagged': False,
        }, 201)
        second_path = f'/runners/{second["id"]}'
        cleanup.callback(call, second_path, 'DELETE', expected=204)
        runner_first = runner_process(root / 'first', env, base, args.runner, 'first', first['token'], cleanup)
        runner_second = runner_process(root / 'second', env, base, args.runner, 'second', second['token'], cleanup)
        for path, record, (_, system, _), access in (
            (first_path, first, runner_first, 'not_protected'), (second_path, second, runner_second, 'ref_protected'),
        ):
            detail = call(path)
            assert detail['access_level'] == access and detail['paused'] is False
            assert detail['run_untagged'] is False and 'token' not in detail
            exchanged = verify(record['token'], system, 200)
            assert exchanged['token'] == record['token'] and exchanged['id'] == record['id']

        def all_online():
            rows = {r['id']: r for r in call(scope + '/runners')}
            return all(rows.get(r['id'], {}).get('status') == 'online' for r in (first, second))

        wait_for(all_online, 'both dedicated Runner managers must be online')

        def ci_job(name, tags, *, hold=False, timeout=None, artifact=False, manual=False):
            calls = quote(str(root / (name + '.executions')))
            release = root / (name + '.release')
            script = ['set -eu', 'test "$(git rev-parse HEAD)" = "$CI_COMMIT_SHA"',
                      f'printf "%s\\n" "$CI_JOB_ID" >> {calls}', f'echo fixture-{name}']
            if hold:
                script.append(f'while ! test -f {quote(str(release))}; do sleep .1; done')
                cleanup.callback(release.touch)
            job = {'script': script}
            if tags:
                job['tags'] = tags
            if timeout:
                job['timeout'] = timeout
            if manual:
                job['when'] = 'manual'
            if artifact:
                script.extend(['GIT_TERMINAL_PROMPT=0 git ls-remote --exit-code origin HEAD >/dev/null 2>&1',
                               'echo fixture-after-revocation', 'printf "%s\\n" "$CI_JOB_ID" > issued-job.txt'])
                job['artifacts'] = {'paths': ['issued-job.txt']}
            # JSON quoting keeps the YAML literal shell strings and absolute paths intact.
            return name + ': ' + json.dumps(job) + '\n'

        branches = set()

        def commit(branch, *jobs):
            commit = call(scope + '/repository/commits', 'POST', {
                'branch': branch, 'commit_message': 'Exercise the Runner queue',
                'actions': [{'action': 'update' if branch in branches else 'create',
                             'file_path': '.gitlab-ci.yml', 'content': ''.join(jobs)}],
            }, 201)
            branches.add(branch)
            return commit['id']

        def pipeline(sha, ref):
            query = scope + '/pipelines?' + urlencode({'sha': sha, 'ref': ref})
            rows = wait_for(lambda: call(query), 'no push pipeline', timeout=55)
            return f'{scope}/pipelines/{rows[0]["id"]}'

        def push(branch, *jobs):
            return pipeline(commit(branch, *jobs), branch)

        def jobs(path):
            return {job['name']: job for job in call(path + '/jobs')}

        def state(path, name, status):
            def read():
                job = jobs(path).get(name)
                return job if job and job['status'] == status else None
            return wait_for(read, f'{name} did not reach {status}', timeout=60)

        def owned(path, name, status, runner):
            job = state(path, name, status)
            assert job['runner']['id'] == runner['id'], (name, 'unexpected Runner')
            process = runner_first if runner == first else runner_second
            manager = job['runner_manager']
            assert manager['system_id'] == process[1] and manager['version'] == '19.6.0', (name, 'wrong manager')
            assert manager['contacted_at'] and process[0].poll() is None, (name, 'no active Runner heartbeat')
            return job

        def once(name, *attempts):
            log = root / (name + '.executions')
            wait_for(lambda: log.exists(), f'{name} did not reach checkout and script')
            assert log.read_text().splitlines() == [str(attempt['id']) for attempt in attempts], name

        def job_action(job, verb, expected):
            return call(f'{scope}/jobs/{job["id"]}/{verb}', 'POST', expected=expected)

        unprotected = push('unprotected', ci_job('public_ref', ['common']),
                           ci_job('blocked_protected', ['second']), ci_job('wrong_tag', ['common', 'unknown']),
                           ci_job('untagged', []))
        job = owned(unprotected, 'public_ref', 'success', first)
        once('public_ref', job)
        for name in ('blocked_protected', 'wrong_tag', 'untagged'):
            pending = state(unprotected, name, 'pending')
            assert pending['runner'] is None
        call(unprotected + '/cancel', 'POST')

        contention = push(default_branch, ci_job('contended', ['common'], hold=True))
        held = state(contention, 'contended', 'running')
        winner = next(r for r in (first, second) if held['runner']['id'] == r['id'])
        assert all(worker[0].poll() is None for worker in (runner_first, runner_second))
        once('contended', held)
        (root / 'contended.release').touch()
        owned(contention, 'contended', 'success', winner)
        once('contended', held)
        assert len(call(contention + '/jobs?include_retried=true')) == 1

        concurrent = push(default_branch, ci_job('held', ['first'], hold=True),
                          ci_job('neighbor', ['second'], hold=True))
        held = owned(concurrent, 'held', 'running', first)
        neighbor = owned(concurrent, 'neighbor', 'running', second)
        once('held', held)
        once('neighbor', neighbor)
        pause = call(first_path, 'PUT', {'paused': True})
        assert pause['paused'] is True and pause['active'] is False
        verify(first['token'], runner_first[1], 200)
        (root / 'neighbor.release').touch()
        once('neighbor', owned(concurrent, 'neighbor', 'success', second))
        assert jobs(concurrent)['held']['status'] == 'running'
        assert job_action(held, 'cancel', 201)['status'] in ('canceling', 'canceled')
        state(concurrent, 'held', 'canceled')
        retry = job_action(held, 'retry', 201)
        assert retry['id'] != held['id']
        assert state(concurrent, 'held', 'pending')['id'] == retry['id']

        available = push(default_branch, ci_job('available', ['common'], manual=True))
        approved = state(available, 'available', 'manual')
        assert job_action(approved, 'play', 200)['status'] in ('pending', 'running')
        once('available', owned(available, 'available', 'success', second))
        assert jobs(concurrent)['held']['status'] == 'pending'
        (root / 'held.release').touch()
        resume = call(first_path, 'PUT', {'active': True})
        assert resume['paused'] is False and resume['active'] is True
        repaired = owned(concurrent, 'held', 'success', first)
        once('held', held, repaired)
        assert repaired['id'] == retry['id']
        attempts = call(concurrent + '/jobs?include_retried=true')
        assert {j['id']: j['status'] for j in attempts if j['name'] == 'held'} == {
            held['id']: 'canceled', repaired['id']: 'success',
        }

        live = push(default_branch, ci_job('revoked', ['first'], hold=True, artifact=True),
                    ci_job('survivor', ['second'], hold=True))
        revoked = owned(live, 'revoked', 'running', first)
        once('revoked', revoked)
        surviving = owned(live, 'survivor', 'running', second)
        once('survivor', surviving)

        def download(suffix):
            code, data = smoke.api(base, f'/api/v4{scope}/jobs/{revoked["id"]}{suffix}', 'Bearer ' + token)
            assert code == 200 and first['token'].encode() not in data, suffix
            return data

        def before_revocation():
            data = download('/trace')
            return data if marker_count(data, 'fixture-revoked') == 1 else None

        prefix = wait_for(before_revocation, 'first job did not publish its initial trace')
        call(first_path, 'DELETE', expected=204)
        first_revoked = True
        verify(first['token'], runner_first[1], 403)
        code, _ = smoke.api(base, '/api/v4/jobs/request', None, 'POST', {
            'token': first['token'], 'system_id': runner_first[1],
        })
        assert code == 403, ('revoked Runner polled the queue', code)
        verify(second['token'], runner_second[1], 200)
        (root / 'revoked.release').touch()
        (root / 'survivor.release').touch()
        once('survivor', owned(live, 'survivor', 'success', second))
        once('revoked', state(live, 'revoked', 'success'))
        final_trace = download('/trace')
        assert final_trace.startswith(prefix) and marker_count(final_trace, 'fixture-after-revocation') == 1
        with zipfile.ZipFile(io.BytesIO(download('/artifacts'))) as archive:
            assert archive.read('issued-job.txt') == (str(revoked['id']) + '\n').encode()

        sha = commit('unprotected', 'workflow: {rules: [{if: "$CI_COMMIT_TAG"}]}\n',
                     ci_job('tag_ref', ['second']))
        call(scope + '/protected_tags', 'POST', {'name': 'secure-*', 'create_access_level': 40}, 201)
        for tag in ('plain-release', 'secure-release'):
            call(scope + '/repository/tags', 'POST', {'tag_name': tag, 'ref': sha}, 201)
        plain = pipeline(sha, 'plain-release')
        secure = pipeline(sha, 'secure-release')
        secured = owned(secure, 'tag_ref', 'success', second)
        once('tag_ref', secured)
        assert state(plain, 'tag_ref', 'pending')['runner'] is None
        changed = call(second_path, 'PUT', {'access_level': 'not_protected'})
        assert changed['access_level'] == 'not_protected'
        once('tag_ref', secured, owned(plain, 'tag_ref', 'success', second))
        restored = call(second_path, 'PUT', {'access_level': 'ref_protected'})
        assert restored['access_level'] == 'ref_protected'

        timeout = push(default_branch, ci_job('timed', ['second'], hold=True, timeout='12 seconds'))
        failed = owned(timeout, 'timed', 'failed', second)
        assert failed['failure_reason'] == 'job_execution_timeout'
        once('timed', failed)
        return {'token_exchange': 'verified', 'protected_selection': ['branch', 'tag', 'updated_on_live_runner'],
                'untagged_default': True, 'settings_updates': 'persisted_and_validated',
                'ineligible_jobs': ['protected_only_on_unprotected_ref', 'missing_tag', 'untagged'],
                'contended_job_executions': 1, 'concurrent_runners': 2, 'active_manager_reported': True,
                'manual_play_on_other_runner_while_paused': 'success', 'cancel': 'canceled', 'retry': 'success',
                'revoked_registration': 403, 'issued_job_after_revocation': 'success',
                'git_trace_and_artifact_after_revocation': 'available',
                'other_runner_after_revocation': 'success', 'timeout': 'job_execution_timeout'}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    args.runner = args.runner.resolve()
    version = subprocess.check_output([args.runner, '--version'], text=True, timeout=15)
    assert re.search(r'^Version:\s+19\.6\.0$', version, re.MULTILINE), 'expected GitLab Runner 19.6.0'
    with disposable_server(args.base, prefix='runner-contention-') as (root, env, base, _, token):
        result = exercise(root, env, base, token, args)
    args.output.write_text(json.dumps({'upstream': PIN, 'runner': '19.6.0', 'results': result}, indent=2) + '\n')
