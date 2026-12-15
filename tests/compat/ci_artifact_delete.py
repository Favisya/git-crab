"""Compare ZIP and member downloads and deletion of a Runner archive with stock GitLab CE."""
import argparse
from hashlib import sha256
import io
import json
from math import ceil
from pathlib import Path
from random import Random
import subprocess
from time import perf_counter
from urllib.error import HTTPError
from urllib.parse import quote, urlencode
from urllib.request import Request, urlopen
from uuid import uuid4
from zipfile import ZipFile

from ci_rules import run_job
from run import HERE, PIN, api, git, disposable_server, smoke

JOB_SCHEMA = 'public_api/v4/job.json'
SCHEMA_ROOT = 'spec/fixtures/api/schemas'


def exercise(root, env, base, username, token, args):
    label = 'ci-delete-artifact-' + uuid4().hex[:8]

    def call(path, method='GET', data=None, expected=200, credential=token):
        status, body = api(base, credential, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    project = (call('/projects/' + quote(args.project, safe='')) if args.project else
               call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                          'initialize_with_readme': True}, 201))
    assert project['visibility'] == 'private'
    scope = f"/projects/{project['id']}"
    peer = (env['QA_PEER_TOKEN'] if args.base else
            smoke.run(smoke.BINARY, 'create-user', 'artifact-peer', env=env).stdout.decode().strip())
    peer_id = call('/user', credential=peer)['id']
    member = scope + f'/members/{peer_id}'
    call(member, expected=404)

    work = root / 'repo'
    smoke.git(env, 'init', '-b', 'main', work)
    (work / '.gitlab-ci.yml').write_text(f'''
produce:
  tags: [{label}]
  script:
    - echo artifact-delete-fixture > payload.txt
    - mkdir -p "reports ü/more"
    - echo nested-archive-entry > "reports ü/summary 01.txt"
    - echo leaf > "reports ü/more/leaf.txt"
    - chmod 640 "reports ü/summary 01.txt"
    - echo keep-file > keep
    - python3 -c 'from random import Random; open("payload.bin", "wb").write(Random(1962).randbytes(2 * 1024 * 1024))'
    - echo workflow-rule-variable-verified
  artifacts:
    paths: [payload.txt, payload.bin, "reports ü/summary 01.txt", "reports ü/more/leaf.txt", keep]
''')
    smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
    smoke.git(env, '-c', 'user.name=CI Artifact QA', '-c', 'user.email=ci@example.invalid',
              'commit', '-m', 'Disposable artifact deletion fixture', cwd=work)
    remote = base + '/' + project['path_with_namespace'] + '.git'
    smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + label, cwd=work,
              credentials=smoke.auth(username, token))
    job_path = None
    added = False
    try:
        assert run_job(root, env, base, token, project['id'], label, label, args.runner, {'produce'})
        pipeline, = call(scope + '/pipelines?' + urlencode({'ref': label, 'source': 'push'}))
        job, = call(scope + f"/pipelines/{pipeline['id']}/jobs")
        assert job['status'] == 'success'
        job_path = scope + f"/jobs/{job['id']}"
        archive_path = job_path + '/artifacts'

        def download(credential, etag=None, entry=''):
            headers = {'PRIVATE-TOKEN': credential} if credential is not None else {}
            if etag is not None:
                headers['If-None-Match'] = etag
            request = Request(base + '/api/v4' + archive_path + entry, headers=headers)
            try:
                with urlopen(request, timeout=15) as response:
                    return response.status, response.headers, response.read()
            except HTTPError as error:
                return error.code, error.headers, error.read()

        status, headers, uploaded = download(token)
        assert status == 200, status
        archive_digest = sha256(uploaded).hexdigest()
        etag = headers['ETag']
        assert etag == '"' + archive_digest + '"', etag
        status, headers, body = download(token, etag)
        assert (status, headers['ETag'], body) == (304, etag, b'')
        status, headers, body = download(token, '"stale"')
        assert (status, headers['ETag'], body) == (200, etag, uploaded)
        assert download(peer, etag)[0] == 404
        with ZipFile(io.BytesIO(uploaded)) as archive:
            assert archive.read('payload.txt') == b'artifact-delete-fixture\n'
            assert archive.read('payload.bin') == Random(1962).randbytes(2 * 1024 * 1024)

        nested = 'reports ü/summary 01.txt'
        resource = '/' + quote(nested, safe='/')
        entry_tag = '"' + sha256((archive_digest + ':' + nested).encode()).hexdigest() + '"'
        status, headers, entry = download(token, entry=resource)
        assert (status, entry) == (200, b'nested-archive-entry\n'), status
        assert headers['ETag'] == entry_tag
        assert headers['Content-Type'] == 'text/plain; charset=utf-8', headers['Content-Type']
        assert headers['Content-Disposition'] == 'attachment; filename="summary 01.txt"'
        status, headers, body = download(token, entry_tag, resource)
        assert (status, headers['ETag'], body) == (304, entry_tag, b'')
        assert download(peer, entry_tag, resource)[0] == 404
        assert download(None, entry=resource)[0] == 404
        assert download(token, entry='/missing.txt')[0] == 404
        status, _, body = download(token, entry='/keep')
        assert (status, body) == (200, b'keep-file\n'), status

        def tree(**filters):
            status, headers, body = download(token, entry='/tree?' + urlencode(filters))
            assert status == 200, (status, filters)
            return headers, json.loads(body)

        headers, root_entries = tree()
        assert headers['X-Total'] == '4'
        assert [row['path'] for row in root_entries] == ['reports ü/', 'keep', 'payload.bin', 'payload.txt']
        assert root_entries[0] == {'path': 'reports ü/', 'name': 'reports ü',
                                   'type': 'directory', 'mode': None}, root_entries[0]
        headers, ordered = tree(recursive='true')
        assert [row['path'] for row in ordered] == ['keep', 'payload.bin', 'payload.txt', 'reports ü/'], ordered
        assert headers['X-Total'] == '4'
        headers, nested_entries = tree(path='./reports ü/', per_page=1, page=2)
        assert (headers['X-Total'], headers['X-Page'], headers['X-Prev-Page']) == ('2', '2', '1')
        assert nested_entries == [{'path': nested, 'name': 'summary 01.txt', 'type': 'file',
                                   'mode': '000640', 'size': len(entry)}], nested_entries
        _, leaf = tree(path='reports ü/more')
        assert [row['name'] for row in leaf] == ['leaf.txt']
        assert download(token, entry='/tree?path=missing')[0] == 404
        assert download(peer, entry='/tree')[0] == 404
        assert download(None, entry='/tree')[0] == 404
        timing = {}
        if args.samples:
            for name, validator, expected in [('download_200', None, 200), ('cached_304', etag, 304)]:
                elapsed = []
                for _ in range(args.samples + 5):
                    start = perf_counter()
                    result, _, _ = download(token, validator)
                    elapsed.append((perf_counter() - start) * 1000)
                    assert result == expected
                durations = sorted(elapsed[5:])
                timing[name] = {f'p{p}_ms': round(durations[ceil(p / 100 * args.samples) - 1], 3)
                                for p in (50, 95)}
            timing.update(zip_bytes=len(uploaded), warmup=5, samples=args.samples)
        status, trace = smoke.api(base, '/api/v4' + job_path + '/trace', 'Bearer ' + token)
        assert status == 200 and b'workflow-rule-variable-verified' in trace

        call(archive_path, 'DELETE', expected=401, credential='')
        call(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 30}, 201)
        added = True
        assert download(peer, entry=resource)[0] == 200
        call(archive_path, 'DELETE', expected=403, credential=peer)
        assert smoke.api(base, '/api/v4' + archive_path, 'Bearer ' + token) == (200, uploaded)
        call(scope + '/jobs/9007199254740991/artifacts', 'DELETE', expected=404)

        call(member, 'PUT', {'access_level': 40})
        call(archive_path, 'DELETE', expected=204, credential=peer)
        status, _ = smoke.api(base, '/api/v4' + archive_path, 'Bearer ' + token)
        assert status == 404, status
        assert download(token, etag)[0] == 404
        assert download(token, entry_tag, resource)[0] == 404
        assert download(token, entry='/tree')[0] == 404
        after = call(job_path)
        assert after['status'] == 'success'
        assert not after.get('artifacts_file')
        assert all(row['file_type'] not in ('archive', 'metadata') for row in after['artifacts'])
        cases = [{'route': job_path, 'schema': JOB_SCHEMA, 'http': 200, 'body': after}]
        validation = subprocess.run(
            [env.get('RUBY', 'ruby'), HERE/'schemas.rb', args.upstream/SCHEMA_ROOT],
            env=env, input=json.dumps(cases), text=True, capture_output=True, check=True,
        )
        check, = json.loads(validation.stdout)
        assert not check['errors'], check['errors']
        assert smoke.api(base, '/api/v4' + job_path + '/trace', 'Bearer ' + token) == (200, trace)
        call(archive_path, 'DELETE', expected=204)
        job_path = None
        return {'runner_upload_content_verified': True,
                'archive_etag_matches_sha256': True,
                'conditional_get_distinguishes_matching_and_stale_tags': True,
                'conditional_get_checks_access_and_archive_existence': True,
                'nested_file_bytes_and_headers_match': True,
                'distinct_member_etag_and_conditional_get': True,
                'missing_private_and_erased_members_return_404': True,
                'literal_keep_file_and_keep_action_share_route': True,
                'archive_tree_matches_order_modes_and_pagination': True,
                'archive_tree_respects_access_path_and_deletion': True,
                'anonymous_and_developer_cannot_remove_archive': True,
                'unknown_job_returns_404': True,
                'maintainer_removes_archive_and_job_metadata': True,
                'job_response_passes_original_ce_schema': True,
                'job_status_and_trace_preserved': True,
                'repeated_delete_returns_204': True} | ({'timing': timing} if timing else {})
    finally:
        try:
            if job_path:
                api(base, token, job_path + '/artifacts', 'DELETE')
        finally:
            try:
                if added:
                    call(member, 'DELETE', expected=204)
            finally:
                call(scope + '/repository/branches/' + label, 'DELETE', expected=204)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--project', help='Disposable private CE project')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--samples', type=int, default=0, help='Measure sequential GETs per variant after five warm-ups')
    args = parser.parse_args()
    if args.base and not args.project:
        parser.error('provide a disposable private CE project')
    if args.samples < 0:
        parser.error('sample count must be nonnegative')
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert not git(args.upstream, 'diff', 'HEAD', '--', SCHEMA_ROOT)
    with disposable_server(args.base, prefix='forge-artifact-delete-') as (root, env, base, owner, token):
        report = exercise(root, env, base, owner, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: Runner ZIP, member downloads, conditional GET, deletion and permissions')
