"""Retry a private cross-project mirror while the new official Runner job is held."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from time import sleep
from urllib.parse import urlencode, urlsplit
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, server, smoke

MARKER = b'cross-project-retry-verified'


def exercise(args, root, env, base, username, token, peer_token=None):
    label = 'mirror-retry-' + uuid4().hex[:8]
    target_tag = label + '-target'
    source_tag = label + '-source'
    allow = root / 'retry-allowed'
    release = root / 'retry-release'

    def call(path, method='GET', payload=None, expected=200, credential=token):
        code, response = api(base, credential, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return response

    with ExitStack() as cleanup:
        def project(suffix, ref, yaml):
            row = call('/projects', 'POST', {'name': label + '-' + suffix, 'visibility': 'private',
                       'initialize_with_readme': True, 'default_branch': 'main', 'auto_devops_enabled': False}, 201)
            path = f"/projects/{row['id']}"
            cleanup.callback(call, path, 'DELETE', expected=202)
            remote = base + '/' + row['path_with_namespace'] + '.git'
            credentials = smoke.auth(username, token)
            repo = root / suffix
            smoke.git(env, 'clone', '--branch', 'main', remote, repo, credentials=credentials)
            (repo / '.gitlab-ci.yml').write_text(yaml)
            smoke.git(env, 'add', '.gitlab-ci.yml', cwd=repo)
            smoke.git(env, '-c', 'user.name=CI QA', '-c', 'user.email=ci@example.invalid', 'commit',
                      '-m', 'Add private mirror retry fixture', cwd=repo)
            sha = git(repo, 'rev-parse', 'HEAD')
            smoke.git(env, 'push', remote, f'HEAD:refs/heads/{ref}', cwd=repo, credentials=credentials)
            wait_for(lambda: call(path + '/repository/branches/' + ref)['commit']['id'] == sha,
                     'fixture Git revision was not visible')
            return row, path, sha

        target, target_path, target_sha = project('target', 'main', f"""
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "pipeline"'
target:
  tags: [{target_tag}]
  script:
    - test "$CI_PIPELINE_SOURCE" = pipeline
    - echo {MARKER.decode()}
    - |
      if ! test -f '{allow}'; then exit 37; fi
      for attempt in $(seq 1 60); do
        if test -f '{release}'; then exit 0; fi
        sleep 1
      done
      exit 38
""")
        source, source_path, source_sha = project('source', label, f"""
stages: [trigger, verify]
bridge:
  stage: trigger
  trigger:
    project: {target['path_with_namespace']}
    strategy: mirror
after:
  stage: verify
  tags: [{source_tag}]
  script: ['echo {MARKER.decode()}']
""")
        if peer_token:
            peer = call('/user', credential=peer_token)
            call(target_path + '/members', 'POST', {'user_id': peer['id'], 'access_level': 30}, 201)
            if call(target_path + '/repository/branches/main')['protected']:
                call(target_path + '/protected_branches/main', 'DELETE', expected=204)
            call(source_path, expected=404, credential=peer_token)
        selection = urlencode({'ref': label, 'sha': source_sha, 'source': 'push'})
        upstream, = wait_for(lambda: call(source_path + '/pipelines?' + selection), 'source pipeline missing')
        upstream_path = source_path + f"/pipelines/{upstream['id']}"

        def bridge():
            jobs = call(upstream_path + '/bridges')
            return jobs[0] if len(jobs) == 1 else {}

        linked = wait_for(lambda: bridge().get('downstream_pipeline'), 'mirror did not link target')
        assert (linked['project_id'], linked['ref'], linked['sha']) == (target['id'], 'main', target_sha)
        downstream_path = target_path + f"/pipelines/{linked['id']}"
        bridge_id = bridge()['id']

        def current_job():
            row, = call(downstream_path + '/jobs')
            return row

        def snapshot():
            relative = bridge()
            assert relative['id'] == bridge_id and relative['downstream_pipeline']['id'] == linked['id']
            after, = call(upstream_path + '/jobs')
            return {'source_pipeline': call(upstream_path)['status'], 'bridge': relative['status'],
                    'source_after': after['status'], 'target_pipeline': call(downstream_path)['status'],
                    'target_job': current_job()['status']}

        def run_target(status):
            return run_job(root, env, base, token, target['id'], 'main', target_tag, args.runner, {'target'},
                           trace_marker=MARKER, pipeline_source='pipeline', expected_status=status)

        wait_for(lambda: current_job()['status'] == 'pending', 'first job did not become pending')
        first = current_job()
        assert run_target('failed')
        wait_for(lambda: bridge()['status'] == 'failed' and call(upstream_path)['status'] == 'failed',
                 'first failure did not reach the source')
        failed = snapshot()
        assert failed['target_pipeline'] == failed['target_job'] == 'failed', failed

        allow.touch()
        retried = call(downstream_path + '/retry', 'POST', expected=201, credential=peer_token or token)
        assert (retried['id'], retried['sha'], retried['source']) == (linked['id'], target_sha, 'pipeline')
        wait_for(lambda: current_job()['status'] == 'pending', 'retry did not enqueue a new job')
        new_id = current_job()['id']
        assert new_id != first['id']
        wait_for(lambda: call(downstream_path)['status'] == 'running', 'queued retry did not reopen target pipeline')
        unclaimed = snapshot()

        with ThreadPoolExecutor(max_workers=1) as runner:
            attempt = runner.submit(run_target, 'success')
            try:
                wait_for(lambda: current_job()['status'] == 'running', 'official Runner did not claim the retry')
                if peer_token:
                    sleep(3)
                else:
                    wait_for(lambda: bridge()['status'] == 'pending' and
                             call(upstream_path)['status'] == 'running', 'upstream mirror retry was not visible')
                running = snapshot()
            finally:
                release.touch()
            assert attempt.result()

        assert (running['source_pipeline'], running['bridge'], running['source_after']) == (
            ('failed', 'failed', 'skipped') if peer_token else ('running', 'pending', 'created')), running
        wait_for(lambda: bridge()['status'] == 'success' and call(downstream_path)['status'] == 'success',
                 'retried target success did not reach the bridge')
        after = snapshot()
        if not peer_token:
            wait_for(lambda: call(upstream_path + '/jobs')[0]['status'] == 'pending', 'source successor was not released')
            assert call(upstream_path)['status'] == 'running', 'source stopped running while the successor was queued'
            after = snapshot()
            assert run_job(root, env, base, token, source['id'], label, source_tag, args.runner, {'after'},
                           trace_marker=MARKER, pipeline_source='push')
            wait_for(lambda: call(upstream_path)['status'] == 'success', 'source pipeline did not become successful')
        else:
            assert after['source_after'] == 'skipped', after
        finished = snapshot()
        history = call(downstream_path + '/jobs?include_retried=true')
        assert {(job['id'], job['status']) for job in history} == {(first['id'], 'failed'), (new_id, 'success')}
        targets = call(target_path + '/pipelines?' + urlencode({'ref': 'main', 'source': 'pipeline'}))
        assert [row['id'] for row in targets] == [linked['id']]
    return {'upstream': PIN, 'failed': failed, 'unclaimed_retry': unclaimed, 'held_runner_retry': running,
            'after_target_success': after, 'finished': finished, 'bridge_and_pipeline_ids_unchanged': True,
            'old_and_new_attempts_distinct': True, 'retry_actor_can_update_source': peer_token is None}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ce', type=Path, help='Local disposable CE fixture credentials')
    parser.add_argument('--ce-url', default='http://127.0.0.1:29841')
    parser.add_argument('--target-only', action='store_true')
    parser.add_argument('--peer-ce', type=Path, help='Independent local CE fixture granted target access only')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    env = os.environ.copy()
    base = None
    if args.ce:
        credentials = json.loads(args.ce.read_text())
        base = args.ce_url
        assert urlsplit(base).hostname == '127.0.0.1'
        env.update(QA_USERNAME=credentials['username'], QA_TOKEN=credentials['token'])
    with TemporaryDirectory(prefix='ci-mirror-retry-') as directory:
        with server(Path(directory), env, base) as (url, name, token):
            peer_token = None
            if args.target_only:
                if args.ce:
                    assert args.peer_ce
                    peer_token = json.loads(args.peer_ce.read_text())['token']
                else:
                    peer_token = smoke.run(smoke.BINARY, 'create-user', 'mirror-retry-peer',
                                           env=env).stdout.decode().strip()
            report = exercise(args, Path(directory), env, url, name, token, peer_token)
    args.output.write_text(json.dumps(report, indent=2, sort_keys=True) + '\n')
