"""Compare CI archive expiration and retention on a disposable private ref."""
import argparse
from contextlib import ExitStack, contextmanager, nullcontext
from datetime import datetime
import json
from pathlib import Path
import subprocess
import time
from urllib.parse import quote, urlencode
from uuid import uuid4

from ci_rules import run_job
from run import api, disposable_server, smoke


def collect_ce(container, project, newest_id, old_id, job_id):
    # Use the original CE selection and cleanup rules on this fixture only.
    source = f'''
project = Project.find({int(project)})
latest = project.all_pipelines.find({int(newest_id)})
older = project.all_pipelines.find({int(old_id)})
abort "unexpected CI ref" unless latest.ci_ref_id == older.ci_ref_id
ref = latest.ci_ref
abort "unexpected retained pipeline" unless ref.last_unlockable_ci_source_pipeline.id == latest.id &&
  ref.last_successful_ci_source_pipeline.id == latest.id && older.id < latest.id
raise "unexpected job" unless older.builds.where(id: {int(job_id)}).exists?
if older.artifacts_locked?
  candidates = Ci::Refs::EnqueuePipelinesToUnlockService.new.send(:pipelines_scope, ref, latest)
  abort "older pipeline not eligible for unlock" unless candidates.where(id: older.id).exists?
  Ci::UnlockPipelineService.new(older).execute
end
relation = Ci::JobArtifact.where(project_id: project.id, job_id: {int(job_id)},
  partition_id: older.partition_id).expired_and_deletable
result = Ci::JobArtifacts::DestroyBatchService.new(relation).execute
abort "artifact cleanup failed" unless result.fetch(:status) == :success
'''
    task = subprocess.run(
        ['docker', 'exec', '-i', container, '/opt/gitlab/bin/gitlab-rails', 'runner',
         '-e', 'production', '-'],
        input=source, text=True, capture_output=True, timeout=90,
    )
    assert task.returncode == 0, task.stderr[-2000:]


@contextmanager
def hold_archive(env, job_id):
    # The background collector skips locked rows. A separate session keeps the expired
    # archive present while both job endpoints describe it from their own snapshots.
    with subprocess.Popen(
        ['psql', '-XqAt', '-v', 'ON_ERROR_STOP=1', env['DATABASE_URL']],
        env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    ) as holder:
        try:
            holder.stdin.write(
                f'BEGIN; SELECT job_id FROM ci_job_artifacts WHERE job_id={job_id:d} FOR UPDATE NOWAIT;\n'
            )
            holder.stdin.flush()
            assert holder.stdout.readline().strip() == str(job_id)
            yield
        finally:
            holder.stdin.close()


def exercise(root, env, base, username, token, args):
    label = 'ci-retention-' + uuid4().hex[:8]

    def call(path, method='GET', data=None, expected=200, credential=token):
        status, body = api(base, credential, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    project = (call('/projects/' + quote(args.project, safe='')) if args.project else
               call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                          'initialize_with_readme': True}, 201))
    assert project['visibility'] == 'private'
    scope = f"/projects/{project['id']}"
    remote = base + '/' + project['path_with_namespace'] + '.git'
    peer = (env['QA_PEER_TOKEN'] if args.base else
            smoke.run(smoke.BINARY, 'create-user', 'retention-peer', env=env).stdout.decode().strip())
    peer_id = call('/user', credential=peer)['id']
    member = scope + f'/members/{peer_id}'
    call(member, expected=404)
    work = root / 'repo'
    smoke.git(env, 'init', '-b', 'main', work)

    def archive(job):
        return scope + f"/jobs/{job['id']}/artifacts"

    def download(job, entry=''):
        return smoke.api(base, '/api/v4' + archive(job) + entry, 'Bearer ' + token)

    def wait(check, message):
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            if result := check():
                return result
            time.sleep(0.5)
        raise AssertionError(message)

    with ExitStack() as cleanup:
        def publish(case, definitions, status='success'):
            tag = label + '-' + case
            marker = 'archive-retention-' + case
            content = ''
            for name, duration in definitions.items():
                expiration = '    expire_in: "' + duration + '"\n' if duration else ''
                code = '    - exit 17\n' if status == 'failed' else ''
                content += f'''
{name}:
  tags: [{tag}]
  script:
    - echo {marker} > payload.txt
    - echo {marker}
{code}  artifacts:
    paths: [payload.txt]
{expiration}'''
            (work / '.gitlab-ci.yml').write_text(content)
            smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
            smoke.git(env, '-c', 'user.name=Retention QA', '-c', 'user.email=ci@example.invalid',
                      'commit', '-m', 'Artifact retention fixture ' + case, cwd=work)
            sha = smoke.git(env, 'rev-parse', 'HEAD', cwd=work).stdout.decode().strip()
            smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + label, cwd=work,
                      credentials=smoke.auth(username, token))
            if case == 'initial':
                cleanup.callback(call, scope + '/repository/branches/' + label, 'DELETE', expected=204)
            assert run_job(root, env, base, token, project['id'], label, tag, args.runner,
                           set(definitions), trace_marker=marker.encode(), expected_status=status)
            query = urlencode({'ref': label, 'sha': sha, 'source': 'push'})
            pipeline, = call(scope + '/pipelines?' + query)
            pipeline_path = scope + f"/pipelines/{pipeline['id']}"
            wait(lambda: call(pipeline_path)['status'] == status,
                 f'{case} pipeline did not become {status}')
            jobs = call(pipeline_path + '/jobs')
            assert {job['name'] for job in jobs} == definitions.keys()
            assert all(job['status'] == status for job in jobs)
            for job in jobs:
                cleanup.callback(call, archive(job), 'DELETE', expected=204)
            return pipeline['id'], {job['name']: job for job in jobs}

        old_id, jobs = publish('initial', {'short': '1 second'})
        short = jobs['short']
        assert short['artifacts_expire_at'], short['artifacts_expire_at']
        assert short['artifacts_file']['size'] > 0
        assert download(short)[0] == 200
        time.sleep(1.1)
        call(archive(short) + '/keep', 'POST', expected=404)
        assert download(short)[0] == 200
        assert download(short, '/payload.txt') == (200, b'archive-retention-initial\n')
        publish('failed', {'failing': '1 second'}, status='failed')
        short_detail = scope + f"/jobs/{short['id']}"
        assert call(short_detail)['artifacts_file'] == short['artifacts_file']
        assert download(short)[0] == 200
        assert download(short, '/payload.txt')[0] == 200

        sweep_guard = nullcontext() if args.base else hold_archive(env, short['id'])
        with sweep_guard:
            _, jobs = publish('keep', {'pinned': '5 minutes', 'unlimited': 'never'})
            if not args.base:
                assert download(short, '/tree')[0] == 404
                detail = call(short_detail)
                listed, = call(scope + f'/pipelines/{old_id}/jobs')
                for rendered in (detail, listed):
                    assert any(row['file_type'] == 'archive' for row in rendered['artifacts'])
                    assert 'artifacts_file' not in rendered, 'Released archive is no longer available'
        pinned, unlimited = jobs['pinned'], jobs['unlimited']
        delta = (datetime.fromisoformat(pinned['artifacts_expire_at']) -
                 datetime.fromisoformat(pinned['started_at'])).total_seconds()
        assert 299 <= delta <= 360, delta
        assert unlimited['artifacts_expire_at'] is None
        keep = archive(pinned) + '/keep'
        call(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 20}, 201)
        cleanup.callback(call, member, 'DELETE', expected=204)
        call(keep, 'POST', expected=403, credential=peer)
        call(member, 'PUT', {'access_level': 30})
        assert call(keep, 'POST', credential=peer)['artifacts_expire_at'] is None
        assert call(keep, 'POST', credential=peer)['artifacts_expire_at'] is None

        newest, jobs = publish('latest', {'normal': None})
        default = jobs['normal']
        default_delta = (datetime.fromisoformat(default['artifacts_expire_at']) -
                         datetime.fromisoformat(default['started_at'])).total_seconds()
        assert 30 * 86400 - 1 <= default_delta <= 30 * 86400 + 60, default_delta
        if args.base:
            collect_ce(args.ce_container, project['id'], newest, old_id, short['id'])
        wait(lambda: download(short)[0] == 404, 'superseded archive did not expire')
        assert download(short, '/payload.txt')[0] == 404
        for job in (pinned, unlimited, default):
            assert download(job)[0] == 200
            detail = call(scope + f"/jobs/{job['id']}")
            assert detail['artifacts_file'] == job['artifacts_file']
        return {
            'latest_success_remains_downloadable_after_expiry_and_failed_successor': True,
            'expired_archive_cannot_be_kept': True,
            'expired_superseded_archive_deleted': True,
            'member_download_respects_expiry_and_root_retention': True,
            'configured_and_default_retention_timestamp_verified': True,
            'never_and_kept_archives_survive_supersession': True,
            'reporter_denied_and_developer_can_keep': True,
        }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--project', help='Disposable private CE project')
    parser.add_argument('--ce-container', help='Disposable stock CE container used for scoped cleanup')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.base and not (args.project and args.ce_container):
        parser.error('provide a disposable private CE project and lab container')
    with disposable_server(args.base, prefix='forge-artifact-retention-') as (root, env, base, owner, token):
        report = exercise(root, env, base, owner, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: Runner expiry deadlines, latest-success retention, keep and cleanup')
