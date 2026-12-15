"""Verify project-wide artifact expiry and deleted refs with real Shell Runner ZIPs."""

import argparse
from contextlib import ExitStack
import io
import json
import os
from pathlib import Path
import subprocess
from urllib.parse import quote, urlencode
from uuid import uuid4
import zipfile

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, disposable_server, smoke


def rails(container, source):
    result = subprocess.run(
        ['docker', 'exec', '-i', container, '/opt/gitlab/bin/gitlab-rails', 'runner', '-e', 'production', '-'],
        input=source, text=True, capture_output=True, timeout=240,
    )
    assert result.returncode == 0, result.stderr[-1500:]
    return result.stdout.strip()


def unlock_ce(container, project_id, jobs, before=None):
    sources = json.dumps([job['pipeline']['id'] for job in jobs])
    newer = f'project.all_pipelines.find({before})' if before else 'nil'
    return rails(container, f'''
project = Project.find({project_id:d})
{sources}.each do |id|
  pipeline = project.all_pipelines.find(id)
  next unless pipeline.artifacts_locked?
  before = {newer}
  candidates = Ci::Refs::EnqueuePipelinesToUnlockService.new.send(:pipelines_scope, pipeline.ci_ref, before)
  abort 'fixture pipeline is not eligible for unlock' unless candidates.exists?(id: id)
  Ci::UnlockPipelineService.new(pipeline).execute
end
''')


def collect_ce(container, project_id, jobs):
    remove_ids = json.dumps([job['id'] for job in jobs])
    return rails(container, f'''
project = Project.find({project_id:d})
scope = Ci::JobArtifact.for_project(project.id).where(job_id: {remove_ids}).erasable
deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + 60
while scope.where('expire_at IS NULL OR expire_at > ?', Time.current).exists?
  abort 'scoped expiry from REST worker not observed' if Process.clock_gettime(Process::CLOCK_MONOTONIC) >= deadline
  sleep 0.3
end
deletable = scope.expired_and_deletable
expected = scope.count
abort 'some fixture artifacts are still retained' unless deletable.count == expected
result = Ci::JobArtifacts::DestroyBatchService.new(deletable).execute
abort 'fixture cleanup failed' unless result.fetch(:status) == :success
puts expected
''')


def exercise(root, env, base, user, token, args):
    def call(path, method='GET', payload=None, expected=200, credential=token):
        code, result = api(base, credential, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    def status(path, method='GET', credential=token):
        header = 'Bearer ' + credential if credential else None
        return smoke.api(base, '/api/v4' + path, header, method)

    project_body = {'name': 'artifact-bulk-' + uuid4().hex[:8], 'initialize_with_readme': True,
                    'visibility': 'private', 'auto_devops_enabled': False}
    if args.base:
        project_body['shared_runners_enabled'] = False
    project = call('/projects', 'POST', project_body, 201)
    project_id = project['id']
    scope = f'/projects/{project_id}'
    bulk = scope + '/artifacts'
    peer = (os.environ['QA_PEER_TOKEN'] if args.base else
            smoke.run(smoke.BINARY, 'create-user', 'artifact-peer', env=env).stdout.decode().strip())
    peer_id = call('/user', credential=peer)['id']
    prefix = 'artifact-bulk-' + uuid4().hex[:6]

    def produce(phase, branch, *, initial=False, failed=False, tag_from=None):
        runner_tag = prefix + '-' + phase
        marker = 'artifact-fixture-' + phase
        resolved = ('failed' if failed else 'success')
        if tag_from:
            sha, runner_tag, marker = tag_from
            call(scope + '/repository/tags', 'POST', {'tag_name': branch, 'ref': sha}, 201)
        else:
            content = 'zip_job: ' + json.dumps({
                'tags': [runner_tag], 'script': [f'echo {marker} > payload.txt', f'echo {marker}']
                + (['exit 17'] if failed else []),
                'artifacts': {'paths': ['payload.txt'], 'when': 'always', 'expire_in': 'never'},
            }) + '\n'
            payload = {'branch': branch, 'commit_message': 'Artifact fixture ' + phase,
                       'actions': [{'action': 'create' if initial else 'update', 'file_path': '.gitlab-ci.yml', 'content': content}]}
            if initial:
                payload['start_branch'] = project['default_branch']
            sha = call(scope + '/repository/commits', 'POST', payload, 201)['id']
        query = urlencode({'ref': branch, 'sha': sha, 'source': 'push'})
        pipeline = wait_for(lambda: call(scope + '/pipelines?' + query), f'no pipeline for {phase}')[0]
        assert run_job(root, env, base, token, project_id, branch, runner_tag, args.runner, {'zip_job'},
                       trace_marker=marker.encode(), expected_status=resolved, pipeline_source='push', settle_timeout=45)
        route = f'{scope}/pipelines/{pipeline["id"]}'
        wait_for(lambda: call(route)['status'] == resolved, f'pipeline for {phase} did not settle')
        job, = call(route + '/jobs')
        job['path'] = f'{scope}/jobs/{job["id"]}'
        job['marker'] = marker
        code, raw = status(job['path'] + '/artifacts')
        assert code == 200 and job['status'] == resolved, (phase, code, job['status'])
        with zipfile.ZipFile(io.BytesIO(raw)) as archive:
            assert archive.read('payload.txt') == (marker + '\n').encode()
        return job, (sha, runner_tag, marker)

    with ExitStack() as cleanup:
        cleanup.callback(call, scope, 'DELETE', expected=202)
        assert status(bulk, 'DELETE', None)[0] == 401
        call(bulk, 'DELETE', expected=404, credential=peer)
        call(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 20}, 201)
        call(bulk, 'DELETE', expected=403, credential=peer)
        assert 'keep_latest_artifact' not in call(scope, credential=peer)
        call(scope + f'/members/{peer_id}', 'PUT', {'access_level': 30})
        call(bulk, 'DELETE', expected=403, credential=peer)
        call(scope + f'/members/{peer_id}', 'PUT', {'access_level': 40})
        assert call(scope)['keep_latest_artifact'] is True

        old, _ = produce('older', 'branch/archive', initial=True)
        assert call(old['path'] + '/artifacts/keep', 'POST')['artifacts_expire_at'] is None
        success, commit = produce('new-success', 'branch/archive')
        failed, _ = produce('new-failure', 'branch/archive', failed=True)
        tagged, _ = produce('tag', 'tag/archive', tag_from=commit)
        if args.base:
            unlock_ce(args.ce_container, project_id, [old], before=failed['pipeline']['id'])
        call(bulk, 'DELETE', expected=202, credential=peer)
        if args.base:
            collect_ce(args.ce_container, project_id, [old])
        wait_for(lambda: status(old['path'] + '/artifacts')[0] == 404, 'mass cleanup kept the superseded ZIP', timeout=60)
        for job in (success, failed, tagged):
            assert status(job['path'] + '/artifacts')[0] == 200, job['marker']

        project_off = call(scope, 'PUT', {'keep_latest_artifact': False}, credential=peer)
        assert project_off['keep_latest_artifact'] is False
        unretained, _ = produce('retention-disabled', 'branch/unretained', initial=True)
        assert call(scope, 'PUT', {'keep_latest_artifact': True})['keep_latest_artifact'] is True
        call(bulk, 'DELETE', expected=202)
        if args.base:
            collect_ce(args.ce_container, project_id, [unretained])
        wait_for(lambda: status(unretained['path'] + '/artifacts')[0] == 404,
                 'the latest archive from a pipeline created with retention disabled survived', timeout=60)
        for job in (success, failed, tagged):
            assert status(job['path'] + '/artifacts')[0] == 200, job['marker']

        delete_refs = [('branches', 'branch/archive'), ('tags', 'tag/archive')]
        refs = {ref: f'{scope}/jobs/artifacts/{quote(ref, safe="")}/raw/payload.txt?job=zip_job'
                for _, ref in delete_refs}
        for kind, ref in delete_refs:
            assert status(refs[ref])[0] == 200
            call(scope + f'/repository/{kind}/' + quote(ref, safe=''), 'DELETE', expected=204)
        after_delete = {ref: status(route)[0] for ref, route in refs.items()}
        if args.base:
            unlock_ce(args.ce_container, project_id, [success, failed, tagged])
        call(bulk, 'DELETE', expected=202)
        if args.base:
            collect_ce(args.ce_container, project_id, [success, failed, tagged])
        wait_for(lambda: all(status(job['path'] + '/artifacts')[0] == 404 for job in (success, failed, tagged)),
                 'mass cleanup kept artifacts after removing their refs', timeout=60)
        for job in (old, success, failed, tagged, unretained):
            code, trace = status(job['path'] + '/trace')
            assert code == 200 and job['marker'].encode() in trace, job['marker']
        assert all(status(route)[0] == 404 for route in refs.values())
        return {'mass_delete_http': 202, 'denied': {'anonymous': 401, 'outsider': 404, 'reporter': 403, 'developer': 403},
                'older_kept_zip_removed': True, 'latest_success_and_failed_and_tag_retained': True,
                'project_retention_setting_applies_only_to_new_pipelines': True,
                'ref_lookup_after_delete_before_collection': after_delete,
                'removed_branch_and_tag_allow_cleanup': True, 'logs_preserved': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--ce-container')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert not args.base or args.ce_container
    args.runner = args.runner.resolve()
    with disposable_server(args.base, prefix='artifact-bulk-') as (root, env, base, user, token):
        report = exercise(root, env, base, user, token, args)
    args.output.write_text(json.dumps({'upstream': PIN, 'results': report}, indent=2) + '\n')
