"""Run a real Git LFS Basic Transfer and lock workflow on stock CE or Forge."""

import argparse
from contextlib import ExitStack, contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit
from uuid import uuid4

from run import api, smoke
from lfs import fixture_credentials, request

SELECTED = 'assets/Selected Model.bin'
OTHER = 'assets/Other Model.bin'


@contextmanager
def forge_backend(root, env):
    with smoke.cluster(root, env) as database:
        env['DATABASE_URL'] = database
        actors = []
        for name in ('lfs-owner', 'lfs-peer'):
            token = smoke.run(smoke.BINARY, 'create-user', name, env=env).stdout.decode().strip()
            actors.append({'username': name, 'token': token})
        with smoke.application(root, env) as base:
            yield base, actors


def check_upload_digest(base, seed, auth, batch):
    expected = seed.encode() + b'\0digest check\n'
    descriptor = {'oid': hashlib.sha256(expected).hexdigest(), 'size': len(expected)}
    prepared, = batch('owner', 'upload', [descriptor])
    upload = prepared['actions']['upload']
    address = urlsplit(upload['href'])
    assert (address.scheme, address.netloc) == (urlsplit(base).scheme, urlsplit(base).netloc)
    headers = {'Content-Type': 'application/octet-stream'} | upload.get('header', {})
    damaged = expected[:-1] + b'!'
    status, _, _ = request(upload['href'], auth, 'PUT', damaged, headers)
    assert status in (400, 422), status
    missing, = batch('owner', 'download', [descriptor])
    assert missing['error']['code'] == 404 and 'actions' not in missing
    return status


def ssh_lfs(root, env, call, work, project, seed, ssh):
    hostname, proxy = ssh
    key = root / 'lfs-client-key'
    smoke.run('ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', key, env=env)
    registered = call('/user/keys', 'POST', {'title': 'LFS fixture ' + uuid4().hex[:10],
                                              'key': key.with_suffix('.pub').read_text()}, 201)
    try:
        client = smoke.ssh_context(root, env, key)
        client.pop('FORGE_FIXTURE_USER', None)
        client.pop('FORGE_FIXTURE_TOKEN', None)
        if proxy:
            client['GIT_SSH_COMMAND'] += ' ' + shlex.join(['-o', 'ProxyCommand=' + proxy])

        def git(*command, cwd=work):
            # Git uses SSH authentication, but LFS objects use the authenticated HTTP actions.
            return smoke.git(client, '-c', 'lfs.sshtransfer=never', *command, cwd=cwd)

        remote = 'ssh://git@' + hostname + '/' + project + '.git'
        path = 'assets/SSH Transfer.bin'
        contents = (seed.encode() + b'\0SSH authenticated LFS\n') * 1400
        oid = hashlib.sha256(contents).hexdigest()
        (work / path).write_bytes(contents)
        git('add', path)
        git('commit', '-m', 'Publish SSH-authenticated LFS content')
        git('remote', 'add', 'ssh-origin', remote)
        git('lfs', 'push', '--object-id', 'ssh-origin', oid)
        git('push', 'ssh-origin', 'main')
        checkout = root / 'ssh-reader'
        git('clone', remote, checkout)
        git('lfs', 'install', '--local', cwd=checkout)
        git('lfs', 'fetch', '--include=' + path, 'origin', 'main', cwd=checkout)
        git('lfs', 'checkout', path, cwd=checkout)
        assert (checkout / path).read_bytes() == contents
        return oid
    finally:
        call('/user/keys/' + str(registered['id']), 'DELETE', status=204)


def exercise(root, env, base, owner, peer, seed, ssh=None):
    actors = {'owner': owner, 'peer': peer}
    auth = {key: smoke.auth(actor['username'], actor['token']) for key, actor in actors.items()}
    env = fixture_credentials(root, env | {
        'GIT_LFS_SKIP_SMUDGE': '1', 'GIT_AUTHOR_NAME': 'Paired LFS', 'GIT_COMMITTER_NAME': 'Paired LFS',
        'GIT_AUTHOR_EMAIL': 'lfs-fixture@example.invalid', 'GIT_COMMITTER_EMAIL': 'lfs-fixture@example.invalid',
        'GIT_AUTHOR_DATE': '2001-02-03T12:00:00Z', 'GIT_COMMITTER_DATE': '2001-02-03T12:00:00Z',
    })

    def call(path, method='GET', payload=None, status=200, actor=owner):
        observed, body = api(base, actor['token'], path, method, payload)
        assert observed == status, (method, path, observed, status)
        return body

    project = call('/projects', 'POST', {'name': 'paired-lfs-' + uuid4().hex[:10], 'visibility': 'private',
                   'auto_devops_enabled': False, 'initialize_with_readme': False}, 201)
    assert project['visibility'] == 'private'
    scope = f"/projects/{project['id']}"
    remote = base + '/' + project['path_with_namespace'] + '.git'
    endpoint = remote + '/info/lfs/objects/batch'
    work = root / 'writer'

    def git(*args, actor='owner', cwd=work, check=True):
        user = actors[actor]
        client = env | {'FORGE_FIXTURE_USER': user['username'], 'FORGE_FIXTURE_TOKEN': user['token']}
        return smoke.git(client, *args, cwd=cwd, check=check)

    def batch(actor, operation, objects, status=200):
        observed, _, raw = request(endpoint, auth[actor], 'POST', {
            'operation': operation, 'transfers': ['basic'], 'objects': objects,
        })
        assert observed == status, (actor, operation, observed, status)
        return json.loads(raw)['objects'] if status == 200 else None

    def git_lfs(*args, actor='owner', cwd=work):
        return json.loads(git('lfs', *args, '--json', actor=actor, cwd=cwd).stdout)

    try:
        peer_id = call('/user', actor=peer)['id']
        member = f'{scope}/members/{peer_id}'
        call(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 20}, 201)

        smoke.git(env, 'init', '--template=', '--object-format=sha1', '-b', 'main', work)
        git('lfs', 'install', '--local')
        git('lfs', 'track', '--lockable', '*.bin')
        git('add', '.gitattributes')
        git('commit', '-m', 'Track the LFS paths')
        git('remote', 'add', 'origin', remote)
        git('push', 'origin', 'main')
        (work / 'assets').mkdir()
        contents = {path: (seed.encode() + b'\0' + path.encode() + b'\r\n') * 1200 for path in (SELECTED, OTHER)}
        objects = {path: {'oid': hashlib.sha256(data).hexdigest(), 'size': len(data)}
                   for path, data in contents.items()}
        for path, data in contents.items():
            (work / path).write_bytes(data)
        git('add', 'assets')
        for path, descriptor in objects.items():
            pointer = git('show', ':' + path).stdout
            assert pointer == (f"version https://git-lfs.github.com/spec/v1\n"
                               f"oid sha256:{descriptor['oid']}\nsize {descriptor['size']}\n").encode()

        selected, other = (objects[path] for path in (SELECTED, OTHER))
        git('lfs', 'push', '--object-id', 'origin', selected['oid'])
        downloaded, unavailable = batch('peer', 'download', [selected, other])
        assert downloaded['oid'] == selected['oid'] and 'download' in downloaded['actions']
        assert unavailable['oid'] == other['oid'] and unavailable['error']['code'] == 404
        assert 'actions' not in unavailable

        git('lfs', 'push', '--object-id', 'origin', selected['oid'])
        duplicate, = batch('owner', 'upload', [selected])
        assert duplicate['oid'] == selected['oid'] and not duplicate.get('actions')
        digest_status = check_upload_digest(base, seed, auth['owner'], batch)
        assert git('lfs', 'push', '--object-id', 'origin', other['oid'], actor='peer', check=False).returncode != 0
        still_missing, = batch('owner', 'download', [other])
        assert still_missing['error']['code'] == 404

        git('lfs', 'push', '--object-id', 'origin', other['oid'])
        git('commit', '-m', 'Publish two LFS pointers')
        git('push', 'origin', 'main')
        reader = root / 'reader'
        git('clone', remote, reader, actor='peer')
        git('lfs', 'install', '--local', actor='peer', cwd=reader)
        git('lfs', 'fetch', '--include=' + SELECTED, 'origin', 'main', actor='peer', cwd=reader)
        git('lfs', 'checkout', SELECTED, actor='peer', cwd=reader)
        assert (reader / SELECTED).read_bytes() == contents[SELECTED]
        assert (reader / OTHER).read_bytes() == git('show', 'HEAD:' + OTHER, actor='peer', cwd=reader).stdout

        assert git_lfs('locks', actor='peer', cwd=reader) == []
        assert git('lfs', 'lock', SELECTED, actor='peer', cwd=reader, check=False).returncode != 0
        call(member, 'PUT', {'access_level': 30})
        lock, = git_lfs('lock', SELECTED, actor='peer', cwd=reader)
        assert lock['path'] == SELECTED and lock['owner']['name'] == peer['username']
        assert git('lfs', 'lock', SELECTED, check=False).returncode != 0
        listed, = git_lfs('locks', '--path=' + SELECTED)
        assert listed['id'] == lock['id'] and listed['path'] == SELECTED
        git('lfs', 'unlock', '--id', lock['id'], actor='peer', cwd=reader)
        assert git_lfs('locks', '--path=' + SELECTED) == []

        call(member, 'DELETE', status=204)
        batch('peer', 'download', [selected], 404)
        assert git('lfs', 'fetch', '--include=' + OTHER, 'origin', 'main', actor='peer',
                   cwd=reader, check=False).returncode != 0
        assert git('lfs', 'locks', actor='peer', cwd=reader, check=False).returncode != 0
        git('lfs', 'fetch', '--include=' + OTHER, 'origin', 'main', cwd=reader)
        git('lfs', 'checkout', OTHER, cwd=reader)
        assert (reader / OTHER).read_bytes() == contents[OTHER]
        ssh_oid = ssh_lfs(root, env, call, work, project['path_with_namespace'], seed, ssh) if ssh else None
    finally:
        call(scope, 'DELETE', status=202)

    return {'checks': {'selected': selected, 'other': other, 'missing_object': 404, 'repeat_upload_needed': False,
                       'invalid_digest_not_published': True, 'reporter_selected_checkout': True,
                       'reporter_upload_denied': True, 'reporter_lock_denied': True, 'developer_lock': True,
                       'duplicate_lock_denied': True, 'owner_lists_developer_lock': True, 'developer_unlock': True,
                       'revoked_batch': 404, 'revoked_fetch': 'denied', 'revoked_locks': 'denied',
                       'ssh_authenticated_http_oid': ssh_oid},
            'http_statuses': {'digest_mismatch': digest_status}}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--seed', required=True, help='Unique hexadecimal seed shared by both runs')
    parser.add_argument('--ce-owner', type=Path)
    parser.add_argument('--ce-peer', type=Path)
    parser.add_argument('--base', default='http://127.0.0.1:29841')
    parser.add_argument('--ssh', action='store_true', help='Also run SSH-authenticated HTTP LFS')
    parser.add_argument('--ce-container', help='Reference container for disposable GitLab Shell (--ssh)')
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    assert re.fullmatch('[a-f0-9]{16,64}', args.seed), 'Expected a unique hexadecimal seed'
    assert bool(args.ce_owner) == bool(args.ce_peer)
    env = os.environ.copy()
    with TemporaryDirectory(prefix='paired-lfs-') as temp, ExitStack() as stack:
        root = Path(temp)
        ssh = None
        if args.ce_owner:
            name = 'ce'
            actors = [json.loads(file.read_text()) for file in (args.ce_owner, args.ce_peer)]
            base = args.base.rstrip('/')
            if args.ssh:
                if not args.ce_container:
                    parser.error('--ssh on CE requires --ce-container')
                from git_stock_ssh import stock_proxy

                host_key = root / 'reference-host-key'
                smoke.run('ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', host_key, env=env)
                proxy = stack.enter_context(stock_proxy(args.ce_container, host_key))
                ssh = 'forge-test', proxy
        else:
            name = 'forge'
            base, actors = stack.enter_context(forge_backend(root, env))
            if args.ssh:
                host_key = root / 'repos' / '.forge-ssh-host-key'
                ssh = urlsplit(smoke.ssh_url(root)).netloc.rsplit('@', 1)[-1], None
        if args.ssh:
            public = smoke.run('ssh-keygen', '-y', '-f', host_key, env=env).stdout
            (root / 'known-hosts').write_bytes(b'forge-test ' + public)
        result = exercise(root, env, base, *actors, args.seed, ssh)
    if args.output:
        args.output.mkdir(parents=True, exist_ok=True)
        (args.output / f'{name}-lfs.json').write_text(json.dumps(result, indent=2) + '\n')
        reference = args.output / 'ce-lfs.json'
        if name == 'forge' and reference.exists():
            stock = json.loads(reference.read_text())
            assert result['checks'] == stock['checks'], 'The paired Git LFS workflow differs'
            assert result['http_statuses'] == stock['http_statuses'], (result['http_statuses'], stock['http_statuses'])
    version = smoke.git(env, 'lfs', 'version').stdout.decode().split()[0]
    print(f'PASS {name}: {version}, selected OIDs, repeat, missing blob, private role and lock lifecycle')
    print(f"Mismatched digest returned HTTP {result['http_statuses']['digest_mismatch']} and was not published")
    if args.ssh:
        print('PASS: SSH authentication and HTTP upload/download actions with the ordinary LFS client')
