"""Compare ordinary Runner trace recovery after a lost chunk acknowledgement."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from http.client import HTTPConnection, HTTPSConnection
import json
from pathlib import Path
from threading import Barrier
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen
from uuid import uuid4
import zlib

from ci_deployments import wait_for
from run import PIN, api, git, disposable_server, smoke


def exercise(root, env, base, owner, token, *, legacy_checksum=False):
    label = 'trace-resume-' + uuid4().hex[:8]

    def call(path, method='GET', body=None, status=200):
        observed, payload = api(base, token, path, method, body)
        assert observed == status, (method, path, observed, status)
        return payload

    with ExitStack() as cleanup:
        project = call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                            'auto_devops_enabled': False}, 201)
        scope = f"/projects/{project['id']}"
        cleanup.callback(call, scope, 'DELETE', status=202)
        runner = call('/user/runners', 'POST', {
            'runner_type': 'project_type', 'project_id': project['id'],
            'tag_list': [label], 'run_untagged': False,
        }, 201)
        cleanup.callback(call, f"/runners/{runner['id']}", 'DELETE', status=204)

        work = root / 'checkout'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(json.dumps({
            'trace-resume': {'tags': [label], 'script': 'echo trace recovery'},
        }))
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=Runner QA', '-c', 'user.email=qa@example.test',
                  'commit', '-m', 'Trace recovery fixture', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/trace-resume', cwd=work,
                  credentials=smoke.auth(owner, token))

        manager = 's_' + uuid4().hex[:12]

        def assignment():
            status, raw = smoke.api(base, '/api/v4/jobs/request', None, 'POST', {
                'token': runner['token'], 'system_id': manager,
                'info': {'name': 'gitlab-runner', 'version': '19.6.0', 'platform': 'linux',
                         'architecture': 'amd64', 'executor': 'shell'},
            })
            assert status in (201, 204), status
            return json.loads(raw) if status == 201 else None

        job = wait_for(assignment, 'coordinator did not assign the trace fixture job')
        assert job['job_info']['name'] == 'trace-resume' and job['git_info']['sha'] == sha
        job_url = base + f"/api/v4/jobs/{job['id']}"
        trace_path = f"/api/v4{scope}/jobs/{job['id']}/trace"

        def patch(start, data, inclusive=True, *, advertised_end=None):
            end = start + len(data) - int(inclusive) if advertised_end is None else advertised_end
            req = Request(job_url + '/trace', method='PATCH', data=data, headers={
                'JOB-TOKEN': job['token'], 'Content-Range': f'{start}-{end}', 'Content-Type': 'text/plain',
            })
            try:
                with urlopen(req, timeout=20) as response:
                    assert response.headers['Job-Status'] == 'running'
                    assert int(response.headers['X-GitLab-Trace-Update-Interval']) > 0
                    return response.status, response.headers['Range']
            except HTTPError as response:
                return response.code, response.headers.get('Range')

        def trace(*expected):
            status, raw = smoke.api(base, trace_path, 'Bearer ' + token)
            assert status == 200 and raw in expected, (status, len(raw), tuple(map(len, expected)))

        prefix = b'alpha\npart'
        tail = b' two\n'
        initial = patch(0, prefix, inclusive=False)
        assert initial == (202, '0-10'), initial
        replay = patch(0, prefix)
        assert replay == (202, '0-10'), replay
        conflicting_replay = patch(0, b'omega\npart')
        assert conflicting_replay == (202, '0-10'), conflicting_replay
        trace(prefix)

        start = 6
        retry_data = prefix[start:] + tail
        overlap = patch(start, retry_data)
        assert overlap == (416, '0-10'), overlap
        trace(prefix)
        older = patch(0, prefix[:5])
        assert older == (416, '0-10'), older
        gap = patch(12, tail)
        assert gap == (416, '0-10'), gap
        trace(prefix)
        cursor = int(overlap[1].split('-', 1)[1])
        resumed = patch(cursor, retry_data[cursor - start:], advertised_end=190)
        assert resumed == (202, '0-15'), resumed
        complete = prefix + tail
        trace(complete)

        concurrent = b'concurrent tail\n'
        appended = complete + concurrent
        gate = Barrier(8)

        def contend(kind):
            gate.wait(timeout=10)
            if kind == 'patch':
                result = patch(len(complete), concurrent)
                assert result in ((202, f'0-{len(appended)}'), (409, None)), result
                return result[0]
            if kind == 'poll':
                status, _ = smoke.api(base, f"/api/v4/jobs/{job['id']}", None, 'PUT', {
                    'token': job['token'], 'state': 'running',
                })
                assert status == 200, status
            else:
                trace(complete, appended)
            return None

        contenders = ['patch'] * 4 + ['poll'] * 2 + ['get'] * 2
        with ThreadPoolExecutor(max_workers=len(contenders)) as workers:
            assert 202 in list(workers.map(contend, contenders))
        trace(appended)

        missing = b'interrupted tail\n'
        target = urlsplit(job_url)
        connection_type = HTTPSConnection if target.scheme == 'https' else HTTPConnection
        connection = connection_type(target.hostname, target.port, timeout=15)
        try:
            connection.putrequest('PATCH', target.path + '/trace')
            connection.putheader('JOB-TOKEN', job['token'])
            connection.putheader('Content-Type', 'text/plain')
            connection.putheader('Content-Length', str(len(missing)))
            connection.putheader('Content-Range', f'{len(appended)}-{len(appended) + len(missing) - 1}')
            connection.endheaders(missing[:4])
        finally:
            connection.close()
        trace(appended)
        complete = appended + missing
        assert patch(len(appended), missing) == (202, f'0-{len(complete)}')
        trace(complete)

        def finish():
            checksum = f'crc32:{zlib.crc32(complete):08x}'
            payload = {'token': job['token'], 'state': 'success'}
            if legacy_checksum:
                payload['checksum'] = checksum
            else:
                payload['output'] = {'bytesize': len(complete), 'checksum': checksum}
            status, _ = smoke.api(base, f"/api/v4/jobs/{job['id']}", None, 'PUT', payload)
            assert status in (200, 202), status
            return status == 200

        wait_for(finish, 'coordinator did not accept the recovered trace checksum')
        wait_for(lambda: call(scope + f"/jobs/{job['id']}")['status'] == 'success',
                 'coordinator did not finish the recovered trace job')
        trace(complete)
        return {'initial': initial, 'complete_replay': replay, 'conflicting_replay': conflicting_replay,
                'partial_overlap': overlap,
                'older_prefix_replay': older, 'gap': gap, 'resumed': resumed,
                'trace_unchanged_before_resume': True, 'completed_with_exact_trace_bytes_and_checksum': True,
                'concurrent_append_persisted_once': True, 'interrupted_body_persisted_no_bytes': True,
                'legacy_checksum': legacy_checksum}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--upstream', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--legacy-checksum', action='store_true')
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='forge-runner-trace-resume-') as (root, env, base, owner, token):
        report = exercise(root, env, base, owner, token, legacy_checksum=args.legacy_checksum)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
