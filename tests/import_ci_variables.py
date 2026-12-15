"""Migrate disposable variables from live CE and verify encrypted persistence and replay."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
from urllib.error import HTTPError
from urllib.parse import quote, urlencode
from urllib.request import Request, urlopen

import smoke


@contextmanager
def ce_fixture(config, project_path):
    base = config['base'].rstrip('/') + '/api/v4'
    headers = {'PRIVATE-TOKEN': config['token'], 'Content-Type': 'application/json'}

    def call(path, method='GET', body=None):
        request = Request(base + path, method=method, headers=headers,
                          data=json.dumps(body).encode() if body is not None else None)
        with urlopen(request, timeout=15) as reply:
            data = reply.read()
            return json.loads(data) if data else None

    project = call('/projects/' + quote(project_path, safe=''))
    assert project['visibility'] == 'private'
    path = f"/projects/{project['id']}/variables"
    prefix = 'FORGE_IMPORT_' + secrets.token_hex(5).upper()
    sources = [
        {'key': prefix + '_MASKED', 'value': secrets.token_urlsafe(22), 'masked': True,
         'protected': True, 'description': 'Synthetic CI value for a migration test'},
        {'key': prefix + '_FILE', 'value': 'fixture file contents\nsecond line\n',
         'environment_scope': 'review/*', 'variable_type': 'file'},
        {'key': prefix + '_HIDDEN', 'value': secrets.token_urlsafe(22), 'masked_and_hidden': True},
    ]
    entries = []
    cleanup = []
    try:
        for entry in sources:
            call(path, 'POST', {'raw': True} | entry)
            scope = entry.get('environment_scope', '*')
            suffix = '/' + entry['key'] + '?' + urlencode({'filter[environment_scope]': scope})
            cleanup.append(suffix)
            entries.append(call(path + suffix))
        assert entries[-1]['hidden'] is True and entries[-1]['value'] is None
        yield {'project_id': project['id'], 'variables': entries}, sources[-1]['value']
    finally:
        for suffix in cleanup:
            try:
                call(path + suffix, 'DELETE')
            except HTTPError as error:
                assert error.code == 404, error.code


def exercise(root, snapshot, hidden_value):
    live, restored = root / 'live', root / 'restored'
    live.mkdir()
    restored.mkdir()
    env = os.environ.copy()
    visible, scoped_file, hidden = snapshot['variables']
    with_value = snapshot | {'variables': [visible, scoped_file, hidden | {'value': hidden_value}]}
    scope = '/api/v4/projects/owner%2Fvariable-import/variables'

    def cli(*arguments, **options):
        return smoke.run(smoke.BINARY, *arguments, env=env, **options)

    def invoke(data, directory=live, instance='ce-lab', source=None, check=True):
        slug = data['project_id'] if source is None else source
        result = subprocess.run([smoke.BINARY, 'import-ci-variables', '--owner', 'owner', '--name', 'variable-import',
                                 '--source-instance', instance, '--source-project', str(slug), '--repos', directory / 'repos'],
                                env=env, check=check, input=json.dumps(data).encode(), capture_output=True)
        for variable in with_value['variables']:
            assert variable['value'].encode() not in result.stdout + result.stderr
        return result

    def web(base, method, path, credentials, status, data=None):
        code, raw = smoke.api(base, path, credentials, method, data)
        assert code == status, (method, path, code)
        return json.loads(raw) if raw else None

    def read(base):
        return {variable['key']: variable for variable in web(base, 'GET', scope, owner, 200)}

    with smoke.cluster(live, env) as dsn:
        env['DATABASE_URL'] = dsn
        owner = smoke.auth('owner', cli('create-user', 'owner').stdout.decode().strip())
        other = smoke.auth('other', cli('create-user', 'other').stdout.decode().strip())
        with smoke.application(live, env) as base:
            web(base, 'POST', '/api/v4/projects', owner, 201,
                {'name': 'variable-import', 'visibility': 'private', 'initialize_with_readme': True})
            assert invoke(with_value, check=False).returncode != 0, 'import raced an active storage process'
        assert invoke(snapshot, check=False).returncode != 0, 'import accepted an undisclosed hidden secret'
        assert invoke(with_value, source=snapshot['project_id'] + 1, check=False).returncode != 0

        with smoke.application(live, env) as base:
            assert not read(base), 'failed import published partial variables'
            existing = {'key': scoped_file['key'], 'value': 'different local value',
                        'environment_scope': scoped_file['environment_scope']}
            web(base, 'POST', scope, owner, 201, existing)
        assert invoke(with_value, check=False).returncode != 0
        file_path = scope + '/' + scoped_file['key'] + '?' + urlencode({'filter[environment_scope]': 'review/*'})
        with smoke.application(live, env) as base:
            assert set(read(base)) == {scoped_file['key']}, 'collision did not roll back'
            web(base, 'DELETE', file_path, owner, 204)

        assert b'3 imported' in invoke(with_value).stdout
        assert b'0 imported, 3 previously imported' in invoke(with_value).stdout
        assert invoke(with_value, instance='wrong-ce', check=False).returncode != 0
        encrypted = smoke.run('psql', '-XqAt', dsn, '-c', "SELECT encode(encrypted_value,'hex') FROM ci_project_variables",
                              env=env).stdout.splitlines()
        assert len(encrypted) == 3
        for row in with_value['variables']:
            assert not any(row['value'].encode().hex().encode() in ciphertext for ciphertext in encrypted)

        edited = 'ChangedLocalValueTest'
        with smoke.application(live, env) as base:
            rows = read(base)
            assert set(rows) == {entry['key'] for entry in snapshot['variables']}
            assert all(rows[entry['key']] == entry for entry in snapshot['variables'])
            web(base, 'GET', scope, other, 404)
            web(base, 'PUT', scope + '/' + visible['key'], owner, 200, {'value': edited})
            web(base, 'DELETE', file_path, owner, 204)
        assert b'0 imported, 3 previously imported' in invoke(with_value).stdout
        cli('backup', '--repos', live / 'repos', '--destination', root / 'backup')

    with smoke.cluster(restored, env) as dsn:
        env['DATABASE_URL'] = dsn
        cli('restore', '--repos', restored / 'repos', '--source', root / 'backup')
        assert b'0 imported, 3 previously imported' in invoke(with_value, restored).stdout
        with smoke.application(restored, env) as base:
            rows = read(base)
            assert rows[visible['key']]['value'] == edited
            assert rows[hidden['key']]['value'] is None
            assert scoped_file['key'] not in rows
    print('PASS: live CE scoped variables, encrypted storage, hidden values, role checks, atomic replay and backup restore')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ce', type=Path, required=True)
    parser.add_argument('--project', required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='forge-variable-import-') as directory:
        with ce_fixture(json.loads(args.ce.read_text()), args.project) as (snapshot, hidden_value):
            exercise(Path(directory), snapshot, hidden_value)
