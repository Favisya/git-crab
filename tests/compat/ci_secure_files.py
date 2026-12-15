"""Exercise scoped GitLab secure-file imports and their original API URLs."""

import argparse
import hashlib
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import ProxyHandler, Request, build_opener

from ci_rules import run_job
from run import api, smoke


def request(base, path, token=None, expected=200):
    headers = {'PRIVATE-TOKEN': token} if token else {}
    req = Request(base + '/api/v4' + path, headers=headers)
    try:
        response = build_opener(ProxyHandler({})).open(req, timeout=30)
    except HTTPError as error:
        response = error
    with response:
        assert response.status == expected, (path, response.status, expected)
        return response.headers, response.read()


def runner_download(root, env, base, project, owner, runner, file_id, checksum):
    branch = 'secure-file-fixture'
    work = root / 'client'
    remote = base + '/' + project['path_with_namespace'] + '.git'
    auth = smoke.auth('owner', owner)
    smoke.git(env, 'clone', remote, work, credentials=auth)
    (work / '.gitlab-ci.yml').write_text(f'''
secure_file:
  tags: [{branch}]
  script:
    - curl --silent --show-error --fail --noproxy '*' --header "JOB-TOKEN:$CI_JOB_TOKEN" "$CI_API_V4_URL/projects/$CI_PROJECT_ID/secure_files/{file_id}/download" --output fixture.bin
    - test "$(sha256sum fixture.bin | cut -d ' ' -f1)" = '{checksum}'
    - echo verified-secure-file-download
''')
    smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
    smoke.git(env, '-c', 'user.name=Secure File QA', '-c', 'user.email=fixture@example.invalid',
              'commit', '-m', 'Verify migrated secure file with Runner', cwd=work)
    smoke.git(env, 'push', remote, f'HEAD:refs/heads/{branch}', cwd=work, credentials=auth)
    run_job(root, env, base, owner, project['id'], branch, branch, runner, {'secure_file'},
            trace_marker=b'verified-secure-file-download', settle_timeout=20, pipeline_source='push')


def exercise(root, env, runner):
    tokens = {
        role: smoke.run(smoke.BINARY, 'create-user', role, env=env).stdout.decode().strip()
        for role in ('owner', 'developer', 'reporter', 'outsider')
    }
    owner = tokens['owner']
    with smoke.application(root, env) as base:
        status, project = api(base, owner, '/projects', 'POST', {
            'name': 'secure-file-migration', 'visibility': 'private', 'auto_devops_enabled': False,
            'initialize_with_readme': True,
        })
        assert status == 201
        scope = f"/projects/{project['id']}"
        for role, access in [('developer', 30), ('reporter', 20)]:
            code, user = api(base, tokens[role], '/user')
            assert code == 200 and user['username'] == role
            code, _ = api(base, owner, scope + '/members', 'POST', {'user_id': user['id'], 'access_level': access})
            assert code == 201

    files = root / 'files'
    files.mkdir(mode=0o700)
    manifest = root / 'secure-files.json'
    entries = []
    payloads = {73: b'synthetic signing input\x00\xff', 74: b'{"environment":"test"}\n'}
    for file_id, data in payloads.items():
        (files / f'{file_id}.bin').write_bytes(data)
        entries.append({
            'id': file_id, 'name': f'file-{file_id}.bin', 'checksum': hashlib.sha256(data).hexdigest(),
            'checksum_algorithm': 'sha256', 'created_at': f'2026-01-02T03:04:{file_id - 70:02}.000Z',
            'expires_at': '2027-01-02T03:04:00.000Z' if file_id == 73 else None,
            'metadata': {'id': 'synthetic-only'} if file_id == 73 else None,
            'file_extension': 'bin',
        })
    manifest.write_text(json.dumps({'source_instance': 'disposable-source', 'project_id': 723,
                                    'secure_files': entries}))
    command = (smoke.BINARY, 'import-secure-files', '--owner', 'owner', '--name', project['name'],
               '--repos', root / 'repos', '--files', files, '--source', manifest,
               '--source-instance', 'disposable-source', '--source-project', '723')
    wrong_project = smoke.run(*command[:-1], '724', env=env, check=False)
    assert wrong_project.returncode and b'snapshot source does not match' in wrong_project.stderr
    (files / '74.bin').write_bytes(b'tampered after extraction')
    invalid = smoke.run(*command, env=env, check=False)
    assert invalid.returncode and b'74 differs from its manifest' in invalid.stderr

    def sql(statement):
        return smoke.run('psql', '-XAtq', '-d', env['DATABASE_URL'], '-c', statement, env=env).stdout.decode().splitlines()

    assert sql('SELECT count(*) FROM ci_secure_files') == ['0']
    (files / '74.bin').write_bytes(payloads[74])
    for expected in ({'imported': 2, 'matched': 0, 'locally_deleted': 0},
                     {'imported': 0, 'matched': 2, 'locally_deleted': 0}):
        imported = smoke.run(*command, env=env).stdout
        assert json.loads(imported) == expected
    assert sql('SELECT octet_length(ciphertext) FROM ci_secure_files ORDER BY id') == [
        str(len(data) + 28) for data in payloads.values()
    ]

    with smoke.application(root, env) as base:
        listing = scope + '/secure_files'
        assert api(base, tokens['developer'], listing) == (200, entries[::-1])
        assert api(base, tokens['reporter'], listing)[0] == 403
        assert api(base, tokens['outsider'], listing)[0] == 404
        request(base, listing, expected=401)
        for entry in entries:
            file_id = entry['id']
            item = f'{listing}/{file_id}'
            assert api(base, tokens['developer'], item) == (200, entry)
            headers, data = request(base, item + '/download', tokens['developer'])
            assert headers['Content-Disposition'] == f"attachment; filename={entry['name']}"
            assert headers['Cache-Control'] == 'no-store'
            assert data == payloads[file_id]
            request(base, item + '/download', tokens['reporter'], expected=403)
            assert api(base, tokens['developer'], item, 'DELETE')[0] == 403
        if runner is not None:
            runner_download(root, env, base, project, owner, runner, entries[0]['id'], entries[0]['checksum'])
        assert api(base, owner, f'{listing}/74', 'DELETE')[0] == 204
        assert api(base, owner, scope + '/archive', 'POST')[0] == 201

    imported = smoke.run(*command, env=env).stdout
    assert json.loads(imported) == {'imported': 0, 'matched': 1, 'locally_deleted': 1}
    with smoke.application(root, env) as base:
        assert api(base, owner, scope + '/secure_files') == (200, entries[:1])
        assert api(base, tokens['developer'], scope + '/secure_files') == (200, entries[:1])
        request(base, scope + '/secure_files/74/download', owner, expected=404)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--runner', type=Path, help='Official GitLab Runner executable')
    args = parser.parse_args()
    with TemporaryDirectory(prefix='ci-secure-files-') as name:
        root = Path(name)
        with smoke.cluster(root, os.environ) as dsn:
            exercise(root, os.environ | {'DATABASE_URL': dsn}, args.runner)
    print('PASS: secure-file import, encryption, retry, authorization and restart')
