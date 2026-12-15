"""Check the default CI trace limit with normal sequential wire chunks."""

import argparse
from contextlib import ExitStack
import hashlib
import json
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from run import PIN, api, disposable_server, git, smoke
from runner_execution import claim_job

MIB = 1024 * 1024
LIMIT = 100 * MIB
TAG = 'trace-limit-worker'


def exercise(root, env, base, actor, token):
    def call(path, method='GET', payload=None, expected=200):
        code, result = api(base, token, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    with ExitStack() as cleanup:
        project = call('/projects', 'POST', {
            'name': 'trace-limit-' + uuid4().hex[:8], 'visibility': 'private',
            'auto_devops_enabled': False, 'default_branch': 'main',
        }, 201)
        scope = f"/projects/{project['id']}"
        cleanup.callback(call, scope, 'DELETE', expected=202)
        runner = call('/user/runners', 'POST', {
            'runner_type': 'project_type', 'project_id': project['id'],
            'tag_list': [TAG], 'run_untagged': False,
        }, 201)
        cleanup.callback(call, f"/runners/{runner['id']}", 'DELETE', expected=204)

        work = root / 'checkout'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(json.dumps({
            'write': {'stage': 'build', 'tags': [TAG], 'script': 'echo trace fixture'},
            'after': {'stage': 'test', 'tags': [TAG], 'script': 'echo after trace'},
        }))
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        dated = env | dict.fromkeys(('GIT_AUTHOR_DATE', 'GIT_COMMITTER_DATE'), '2026-12-06T00:00:00Z')
        smoke.git(dated, '-c', 'user.name=Runner QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Trace limit fixture', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  'HEAD:refs/heads/main', cwd=work, credentials=smoke.auth(actor, token))
        job = claim_job(base, runner['token'], 's_' + uuid4().hex[:12])
        assert job['job_info']['name'] == 'write' and job['git_info']['sha'] == sha

        chunk = b'Z' * MIB
        expected_digest = hashlib.sha256()
        trace_endpoint = base + f"/api/v4/jobs/{job['id']}/trace"
        for offset in range(0, LIMIT, MIB):
            end = offset + len(chunk)
            patch = Request(trace_endpoint, method='PATCH', data=chunk, headers={
                'JOB-TOKEN': job['token'], 'Content-Range': f'{offset}-{end - 1}',
                'Content-Type': 'text/plain',
            })
            try:
                response = urlopen(patch, timeout=30)
            except HTTPError as error:
                response = error
            with response:
                if end == LIMIT:
                    assert response.status == 403, (offset, response.status)
                else:
                    assert response.status == 202 and response.headers['Range'] == f'0-{end}', (
                        offset, response.status, response.headers.get('Range'))
                    expected_digest.update(chunk)

        job_route = scope + f"/jobs/{job['id']}"
        failed = wait_for(lambda: (result if (result := call(job_route))['status'] == 'failed' else None),
                          'oversize trace did not fail the job')
        assert failed['failure_reason'] == 'trace_size_exceeded', failed['failure_reason']
        pipeline_route = scope + f"/pipelines/{job['job_info']['pipeline_id']}"
        wait_for(lambda: call(pipeline_route)['status'] == 'failed', 'pipeline did not record the failure')
        jobs = {row['name']: row['status'] for row in call(pipeline_route + '/jobs')}
        assert jobs == {'write': 'failed', 'after': 'skipped'}, jobs

        request = Request(base + '/api/v4' + job_route + '/trace', headers={'Authorization': 'Bearer ' + token})
        digest, received = hashlib.sha256(), 0
        with urlopen(request, timeout=30) as response:
            assert response.status == 200
            for block in iter(lambda: response.read(MIB), b''):
                digest.update(block)
                received += len(block)
        assert received == LIMIT - MIB and digest.digest() == expected_digest.digest(), received
        return {'upstream': PIN, 'git_commit': sha, 'limit_bytes': LIMIT, 'stored_bytes': received,
                'trace_sha256': digest.hexdigest(), 'oversize_status': 403,
                'failure_reason': failed['failure_reason'], 'jobs': jobs}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable pinned GitLab CE with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='f34cap-') as (root, env, base, actor, token):
        if args.base:
            code, version = api(base, token, '/version')
            assert code == 200 and version['version'] == '19.6.2' and PIN.startswith(version['revision'])
        result = exercise(root, env, base, actor, token)
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
