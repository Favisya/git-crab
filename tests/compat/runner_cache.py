"""Verify official Shell Runner fallback restore and project cache clearing."""

import argparse
from contextlib import ExitStack
from hashlib import sha256
import json
from pathlib import Path
import re
import subprocess
import time
from uuid import uuid4
from zipfile import ZipFile

from run import PIN, api, disposable_server, git, smoke

PAYLOAD = b'official-runner-cache-fixture\n'
CACHE_FILE = '.cache-fixture/payload'
SEED_KEY = 'qa-seed-cache'
PROBE_KEY = 'qa-empty-cache'


def exercise(args, root, env, base, user, token):
    def call(path, method='GET', value=None, expected=200):
        status, body = api(base, token, path, method, value)
        assert status == expected, (method, path, status, expected)
        return body

    with ExitStack() as cleanup:
        if args.base:
            version = call('/version')
            assert version['version'] == '19.6.2' and version['revision'] == PIN[:11]
        label = 'runner-cache-' + uuid4().hex[:10]
        project = call('/projects', 'POST', {
            'name': label, 'visibility': 'private', 'default_branch': 'main',
            'auto_devops_enabled': False,
        }, 201)
        scope = '/projects/' + str(project['id'])
        if args.base:
            cleanup.callback(call, scope, 'DELETE', expected=202)
        runner = call('/user/runners', 'POST', {
            'runner_type': 'project_type', 'project_id': project['id'], 'tag_list': [label],
            'run_untagged': False,
        }, 201)
        cleanup.callback(call, f"/runners/{runner['id']}", 'DELETE', expected=204)
        cache = root / 'runner-cache'
        runner_env = {
            'HOME': str(root), 'PATH': env['PATH'], 'LANG': 'C.UTF-8', 'CI_SERVER_URL': base,
            'CONFIG_FILE': str(root / 'config.toml'), 'RUNNER_BUILDS_DIR': str(root / 'builds'),
            'RUNNER_CACHE_DIR': str(cache),
        }

        def invoke(*command, registration=False):
            process = subprocess.run(
                [args.runner, *command], cwd=root,
                env=runner_env | ({'CI_SERVER_TOKEN': runner['token']} if registration else {}),
                stdout=subprocess.DEVNULL, stderr=subprocess.STDOUT, timeout=100,
            )
            assert process.returncode == 0, (command[0], process.returncode)

        invoke('register', '--non-interactive', '--executor', 'shell', '--name', label,
               '--builds-dir', str(root / 'builds'), '--cache-dir', str(cache), registration=True)
        checkout = root / 'fixture'
        smoke.git(env, 'init', '-b', 'main', checkout)
        config = {
            'workflow': {'rules': [{'if': '$CI_PIPELINE_SOURCE == "api"'}]},
            'default': {'tags': [label]},
            'variables': {'GIT_STRATEGY': 'clone'},
            'seed': {
                'rules': [{'if': '$CI_COMMIT_BRANCH == "fixture-seed"'}],
                'cache': {'key': SEED_KEY, 'policy': 'push', 'paths': [CACHE_FILE]},
                'script': ['mkdir -p .cache-fixture', f"printf '%s\\n' official-runner-cache-fixture > {CACHE_FILE}"],
            },
            'probe': {
                'rules': [{'if': '$CI_COMMIT_BRANCH == "fixture-probe"'}],
                'cache': {'key': PROBE_KEY, 'fallback_keys': [SEED_KEY], 'policy': 'pull',
                          'paths': [CACHE_FILE]},
                'script': [
                    f'if test -f {CACHE_FILE}; then '
                    f'test "$(sha256sum {CACHE_FILE} | cut -d " " -f 1)" = "{sha256(PAYLOAD).hexdigest()}" '
                    "&& printf 'QA cache result: %s\\n' HIT; "
                    "else printf 'QA cache result: %s\\n' MISS; fi",
                ],
            },
        }
        (checkout / '.gitlab-ci.yml').write_text(json.dumps(config))
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=checkout)
        smoke.git(env, '-c', 'user.name=Runner Fixture', '-c', 'user.email=runner@example.invalid',
                  'commit', '-m', 'Verify local Runner cache', cwd=checkout)
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/fixture-seed', 'HEAD:refs/heads/fixture-probe',
                  cwd=checkout, credentials=smoke.auth(user, token))
        revision = git(checkout, 'rev-parse', 'HEAD')

        def run(branch):
            pipeline = call(scope + '/pipeline', 'POST', {'ref': branch}, 201)
            assert pipeline['sha'] == revision
            invoke('run-single', '-r', label, '--max-builds', '1', '--wait-timeout', '20')
            deadline = time.monotonic() + 15
            while True:
                job, = call(f"{scope}/pipelines/{pipeline['id']}/jobs")
                if job['status'] in ('success', 'failed', 'canceled'):
                    break
                assert time.monotonic() < deadline, 'Runner job did not finish'
                time.sleep(.2)
            assert job['status'] == 'success', (branch, job['status'])
            assert all(item['file_type'] != 'archive' for item in job['artifacts'])
            status, trace = smoke.api(base, f"/api/v4{scope}/jobs/{job['id']}/trace", 'Bearer ' + token)
            assert status == 200
            return trace

        def archives():
            result = {}
            for path in cache.rglob('cache.zip'):
                with ZipFile(path) as archive:
                    assert archive.read(CACHE_FILE) == PAYLOAD
                result[path.parent.name] = sha256(path.read_bytes()).hexdigest()
            return result

        def cache_keys(trace):
            return [value.decode() for value in re.findall(
                rb'Checking cache for (qa-(?:seed|empty)-cache[\w-]*)\.\.\.', trace)]

        run('fixture-seed')
        saved = archives()
        assert len(saved) == 1, sorted(saved)
        before = run('fixture-probe')
        assert b'QA cache result: HIT' in before
        initial_keys = cache_keys(before)
        assert len(initial_keys) == 2 and initial_keys[-1] in saved, initial_keys
        status, raw = smoke.api(base, '/api/graphql', 'Bearer ' + token, 'POST', {
            'query': 'mutation ClearCache($input: RunnerCacheClearInput!) { runnerCacheClear(input:$input) { clientMutationId errors } }',
            'variables': {'input': {'projectId': f"gid://gitlab/Project/{project['id']}"}},
        })
        assert status == 200
        cleared = json.loads(raw)
        assert cleared == {'data': {'runnerCacheClear': {'clientMutationId': None, 'errors': []}}}, cleared
        after = run('fixture-probe')
        assert b'QA cache result: MISS' in after
        changed_keys = cache_keys(after)
        assert len(changed_keys) == 2 and all(a != b for a, b in zip(initial_keys, changed_keys)), changed_keys
        assert archives() == saved
        run('fixture-seed')
        reseeded = archives()
        assert len(reseeded) == 2 and changed_keys[-1] in reseeded and next(iter(saved)) in reseeded
        restored = run('fixture-probe')
        assert b'QA cache result: HIT' in restored and cache_keys(restored) == changed_keys
        return {
            'runner': '19.6.0', 'executor': 'shell', 'payload_sha256': sha256(PAYLOAD).hexdigest(),
            'before_clear': {'result': 'hit', 'keys': initial_keys},
            'after_clear': {'result': 'miss', 'keys': changed_keys, 'old_archive_unchanged': True},
            'after_reseed': {'result': 'hit', 'keys': changed_keys, 'archive_count': len(reseeded)},
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE. Set QA_USERNAME and QA_TOKEN.')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    args.runner = args.runner.resolve()
    version = subprocess.check_output([args.runner, '--version'], text=True, timeout=15)
    assert re.search(r'^Version:\s+19\.6\.0$', version, re.MULTILINE)
    assert re.search(r'^Git revision:\s+9e4c6b50$', version, re.MULTILINE)
    with disposable_server(args.base, prefix='runner-cache-') as (root, env, base, user, token):
        result = exercise(args, root, env, base, user, token)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
    print('PASS: official Shell Runner restored fallback cache, missed after clear, and restored the new generation')


if __name__ == '__main__':
    main()
