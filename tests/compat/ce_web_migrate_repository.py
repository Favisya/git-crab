"""Prove Rust repository reads on a Git bundle cloned through the full CE web."""
import argparse
import base64
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import time
from urllib.parse import quote, urlsplit
import uuid

from run import PIN, api, smoke

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from ce_web_gateway import gateway


def normalize(value, project_id):
    if isinstance(value, list):
        return [normalize(item, project_id) for item in value]
    if not isinstance(value, dict):
        return value
    result = {key: normalize(item, project_id) for key, item in value.items()}
    if isinstance(result.get('web_url'), str):
        address = urlsplit(result['web_url'])
        result['web_url'] = address.path + (f'?{address.query}' if address.query else '')
    if result.get('project_id') == project_id:
        result['project_id'] = 'same-project'
    return result


def mismatches(reference, candidate, path='$'):
    if type(reference) is not type(candidate):
        yield {'path': path, 'reason': 'type-differs', 'ce': reference, 'forge': candidate}
    elif isinstance(reference, dict):
        for key in sorted(reference.keys() | candidate.keys()):
            entry = path + '.' + key
            if key not in reference:
                yield {'path': entry, 'reason': 'only-in-forge'}
            elif key not in candidate:
                yield {'path': entry, 'reason': 'only-in-ce'}
            else:
                yield from mismatches(reference[key], candidate[key], entry)
    elif isinstance(reference, list):
        if len(reference) != len(candidate):
            yield {'path': path, 'reference_count': len(reference), 'candidate_count': len(candidate)}
        for index, (stock, rust) in enumerate(zip(reference, candidate)):
            yield from mismatches(stock, rust, f'{path}[{index}]')
    elif reference != candidate:
        yield {'path': path, 'reason': 'value-differs', 'ce': reference, 'forge': candidate}


def protection_export(root, base, token, project_id):
    arguments = []
    for kind, access_fields, metadata in (
        ('branches', ('push_access_levels', 'merge_access_levels'),
         ('allow_force_push', 'code_owner_approval_required', 'unprotect_access_levels')),
        ('tags', ('create_access_levels',), ()),
    ):
        end = time.monotonic() + 15
        while True:
            code, rows = api(base, token, f'/projects/{project_id}/protected_{kind}?per_page=100')
            if kind != 'branches' or rows or time.monotonic() >= end:
                break
            # CE can initialize its default branch protection after the first push returns.
            status, main = api(base, token, f'/projects/{project_id}/repository/branches/main')
            if status != 200 or not main['protected']:
                break
            time.sleep(.15)
        assert code == 200 and len(rows) < 100, (kind, code)
        path = root / f'protected_{kind}.ndjson'
        with path.open('w') as export:
            for row in rows:
                assert not row.get('inherited'), 'expected project-owned protection rules'
                item = {key: row[key] for key in ('id', 'name', *metadata) if key in row}
                item['project_id'] = project_id
                for field in access_fields:
                    item[field] = [{key: value for key, value in level.items()
                                    if key in ('id', 'access_level', 'user_id', 'group_id', 'deploy_key_id')}
                                   for level in row[field]]
                export.write(json.dumps(item) + '\n')
        arguments.extend([f'--protected-{kind}', path])
    return arguments


def exercise(args, root, config, fixture):
    source = config['base'].rstrip('/')
    user, credential = config['username'], config['token']
    name = fixture['path'].removeprefix(user + '/')
    assert '/' not in name and fixture['path'] == f'{user}/{name}', 'fixture must use a personal namespace'
    version_status, version = api(source, credential, '/version')
    assert version_status == 200 and version['version'] == '19.6.2' and not version['enterprise']
    assert PIN.startswith(version['revision'])
    source_project_status, source_project = api(source, credential, '/projects/' + quote(fixture['path'], safe=''))
    assert source_project_status == 200 and source_project['visibility'] == 'private' and source_project['default_branch'] == 'main'

    with gateway(args.gateway, source, source) as (port, _):
        encoded = base64.b64encode(f'{user}:{credential}'.encode()).decode()
        env = os.environ | {'NO_PROXY': '', 'no_proxy': '', 'GIT_TERMINAL_PROMPT': '0', 'GIT_CONFIG_COUNT': '2',
                            'GIT_CONFIG_KEY_0': 'http.proxy', 'GIT_CONFIG_VALUE_0': f'http://127.0.0.1:{port}',
                            'GIT_CONFIG_KEY_1': 'http.extraHeader', 'GIT_CONFIG_VALUE_1': 'Authorization: Basic ' + encoded}
        checkout = root / 'ce.git'
        smoke.git(env, 'clone', '--mirror', source + '/' + fixture['path'] + '.git', str(checkout))
        head = smoke.git(env, 'rev-parse', 'refs/heads/main', cwd=checkout).stdout.decode().strip()
        assert head == fixture['head']
        bundle = root / 'ce.bundle'
        smoke.git(env, 'bundle', 'create', str(bundle), '--branches', '--tags', cwd=checkout)
        if args.scratch_source is not None:
            name = args.scratch_source or ('commit-migration-' + uuid.uuid4().hex[:8])
            assert name.startswith('commit-migration-') and '/' not in name
            scratch_path = f'{user}/{name}'
            if args.scratch_source:
                code, source_project = api(source, credential, '/projects/' + quote(scratch_path, safe=''))
                assert code == 200 and source_project['visibility'] == 'private', code
                mr_status, merges = api(source, credential, f"/projects/{source_project['id']}/merge_requests")
                assert mr_status == 200 and not merges, 'use a scratch project without merge requests'
            else:
                code, source_project = api(source, credential, '/projects', 'POST', {
                    'name': name, 'path': name, 'visibility': 'private', 'default_branch': 'main',
                    'auto_devops_enabled': False,
                })
                assert code == 201, code
            assert source_project['path_with_namespace'] == scratch_path
            fixture = {**fixture, 'path': source_project['path_with_namespace']}
            smoke.git(env, 'push', source + '/' + fixture['path'] + '.git',
                      'refs/heads/main', 'refs/heads/docs-update', cwd=checkout)
            rules = f"/projects/{source_project['id']}/protected_branches"
            code, existing = api(source, credential, rules)
            assert code == 200
            if not any(rule['name'] == 'main' for rule in existing):
                code, _ = api(source, credential, rules, 'POST', {
                    'name': 'main', 'push_access_level': 40, 'merge_access_level': 40,
                })
                assert code in (201, 409), code

    protection = protection_export(root, source, credential, source_project['id'])

    with ExitStack() as stack:
        env = os.environ.copy()
        env['DATABASE_URL'] = stack.enter_context(smoke.cluster(root, env))
        token = smoke.run(smoke.BINARY, 'create-user', user, env=env).stdout.decode().strip()
        smoke.run(smoke.BINARY, 'import-repository', '--owner', user, '--name', name, '--source', bundle,
                  '--default-branch', 'main', '--source-project', str(source_project['id']),
                  '--repos', root / 'repos', *protection, env=env)
        base = stack.enter_context(smoke.application(root, env))
        forge_project_status, forge_project = api(base, token, '/projects/' + quote(fixture['path'], safe=''))
        assert forge_project_status == 200 and forge_project['visibility'] == 'private'
        target_copy = root / 'forge.git'
        smoke.git(env, 'clone', '--mirror', base + '/' + fixture['path'] + '.git', str(target_copy), credentials=smoke.auth(user, token))
        visible = ['for-each-ref', '--format=%(refname) %(objectname)', 'refs/heads', 'refs/tags']
        assert smoke.git(env, *visible, cwd=checkout).stdout == smoke.git(env, *visible, cwd=target_copy).stdout
        smoke.git(env, 'fsck', '--full', cwd=target_copy)

        scope = '/projects/' + quote(fixture['path'], safe='') + '/repository'
        cases = {
            'list': '/commits?ref_name=main',
            'list-other-branch': '/commits?ref_name=docs-update',
            'list-stats': '/commits?ref_name=main&with_stats=true',
            'list-all': '/commits?all=true&ref_name=ignored-invalid-name',
            'list-range': '/commits?ref_name=main..docs-update',
            'list-topo-order': '/commits?ref_name=docs-update&order=topo',
            'list-author': '/commits?ref_name=docs-update&author=UI%20Parity',
            'list-author-no-match': '/commits?ref_name=docs-update&author=absent-author',
            'list-since': '/commits?ref_name=docs-update&since=2026-01-14T15%3A00%3A00%2B03%3A00',
            'list-until': '/commits?ref_name=docs-update&until=2026-01-14T11%3A59%3A59Z',
            'list-file-leading-slash': '/commits?ref_name=docs-update&path=%2Fsrc%2Fmain.rs',
            'detail': f'/commits/{head}',
            'diff': f'/commits/{head}/diff',
            'refs': f'/commits/{head}/refs?type=branch',
            'sequence': f'/commits/{head}/sequence',
            'branch': '/branches/main',
        }
        checks = []
        for label, route in cases.items():
            reference_code, reference = api(source, credential, scope + route)
            candidate_code, candidate = api(base, token, scope + route)
            assert reference_code == 200, (label, reference_code)
            differences = list(mismatches(normalize(reference, source_project['id']), normalize(candidate, forge_project['id'])))
            checks.append({'case': label, 'route': route, 'ce_http': reference_code, 'forge_http': candidate_code,
                           'matches': candidate_code == reference_code and not differences, 'differences': differences})

        visitor = smoke.run(smoke.BINARY, 'create-user', 'migration-visitor', env=env).stdout.decode().strip()
        assert api(base, visitor, scope + '/commits?ref_name=main')[0] == 404
        with open(smoke.BINARY, 'rb') as image:
            binary_sha = hashlib.file_digest(image, 'sha256').hexdigest()
        return {'upstream': PIN, 'forge_revision': args.revision, 'forge_binary_sha256': binary_sha,
                'project': fixture['path'], 'head': head,
                'visible_refs_match': True, 'cloned_through_rust_web': True, 'destination_acl_checked': True,
                'normalizations': ['absolute web_url origin', 'numeric project_id of fixture'], 'checks': checks}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--gateway', type=Path, required=True)
    parser.add_argument('--ce', type=Path, required=True)
    parser.add_argument('--fixture', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--revision', required=True)
    parser.add_argument('--scratch-source', nargs='?', const='',
                        help='Republish its two branches in a private CE test project without MRs. Supply its existing commit-migration-* name to reuse it.')
    args = parser.parse_args()
    args.gateway = args.gateway.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='ce-web-migration-') as directory:
        report = exercise(args, Path(directory), json.loads(args.ce.read_text()), json.loads(args.fixture.read_text())['ce'])
    args.output.write_text(json.dumps(report, indent=2, ensure_ascii=False) + '\n')
    for case in report['checks']:
        print(case['case'], case['ce_http'], case['forge_http'], len(case['differences']))
    sys.exit(int(any(not case['matches'] for case in report['checks'])))
