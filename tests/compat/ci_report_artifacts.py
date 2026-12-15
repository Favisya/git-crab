"""Run Cobertura, JaCoCo and job annotations through the official Shell Runner."""

import argparse
from contextlib import ExitStack
import gzip
from hashlib import sha256
from html import unescape
from http.cookiejar import CookieJar
import json
import os
from pathlib import Path
import re
from secrets import token_urlsafe
import subprocess
from urllib import error, parse, request
from uuid import uuid4

from run import PIN, api, disposable_server, git, smoke

COVERAGE = {
    'cobertura': b'<coverage line-rate="1"><sources><source>.</source></sources><packages/></coverage>',
    'jacoco': b'<report name="fixture"><package name="fixture"><sourcefile name="Fixture.java">'
              b'<line nr="1" mi="0" ci="1" mb="0" cb="0"/></sourcefile></package></report>',
}
ANNOTATIONS = {'synthetic': [{'external_link': {
    'label': 'Synthetic reference', 'url': 'https://example.invalid/reference',
}}]}


def signed_in(base, user, password):
    session = request.build_opener(request.HTTPCookieProcessor(CookieJar()))
    signin = base + '/users/sign_in'
    with session.open(signin, timeout=15) as response:
        html = response.read().decode()
    csrf = re.search(r'name="authenticity_token"[^>]*value="([^"]+)"', html)
    if csrf is None:
        csrf = re.search(r'<meta name="csrf-token" content="([^"]+)"', html)
    assert csrf is not None, 'Sign-in form has no CSRF token'
    token = unescape(csrf[1])
    payload = parse.urlencode({
        'authenticity_token': token, 'user[login]': user, 'user[password]': password,
    })
    with session.open(request.Request(signin, data=payload.encode(),
                      headers={'Origin': base, 'Referer': signin}), timeout=15):
        pass
    return session


def exercise(args, root, env, base, user, token):
    def call(path, method='GET', value=None, expected=200):
        status, body = api(base, token, path, method, value)
        assert status == expected, (method, path, status, expected)
        return body

    with ExitStack() as cleanup:
        if args.base:
            version = call('/version')
            assert version['version'] == '19.6.2' and version['revision'] == PIN[:11]
            password = env['QA_PASSWORD']
        else:
            password = token_urlsafe(27)
            subprocess.run([smoke.BINARY, 'set-password', user], env=env,
                           input=(password + '\n').encode(), check=True)
        session = signed_in(base, user, password)
        label = 'runner-reports-' + uuid4().hex[:10]
        project = call('/projects', 'POST', {
            'name': label, 'visibility': 'private', 'default_branch': 'main',
        }, 201)
        scope = f"/projects/{project['id']}"
        if args.base:
            cleanup.callback(call, scope, 'DELETE', expected=202)
        runner = call('/user/runners', 'POST', {
            'runner_type': 'project_type', 'project_id': project['id'],
            'tag_list': [label], 'run_untagged': False,
        }, 201)
        cleanup.callback(call, f"/runners/{runner['id']}", 'DELETE', expected=204)
        runner_env = {'HOME': str(root), 'PATH': env['PATH'], 'CI_SERVER_URL': base,
                      'CONFIG_FILE': str(root / 'config.toml')}

        def runner_command(*command, registration=False, timeout=150):
            process = subprocess.run(
                [args.runner, *command], cwd=root,
                env=runner_env | ({'CI_SERVER_TOKEN': runner['token']} if registration else {}),
                stdout=subprocess.DEVNULL, stderr=subprocess.STDOUT, timeout=timeout,
            )
            assert process.returncode == 0, (command[0], process.returncode)

        runner_command('register', '--non-interactive', '--executor', 'shell', '--name', label,
                       '--builds-dir', str(root / 'builds'), '--cache-dir', str(root / 'cache'),
                       registration=True)
        config = {'workflow': {'rules': [{'if': '$CI_PIPELINE_SOURCE == "api"'}]},
                  'default': {'tags': [label]}}
        checkout = root / 'fixture'
        smoke.git(env, 'init', '-b', 'main', checkout)
        for kind, body in COVERAGE.items():
            path = kind + '.xml'
            (checkout / path).write_bytes(body)
            config[kind] = {'script': ['echo coverage fixture'], 'artifacts': {
                'reports': {'coverage_report': {'coverage_format': kind, 'path': path}},
            }}
        (checkout / 'annotations.json').write_text(json.dumps(ANNOTATIONS))
        config['annotations'] = {'script': ['echo annotations fixture'], 'artifacts': {
            'reports': {'annotations': ['annotations.json']},
        }}
        (checkout / '.gitlab-ci.yml').write_text(json.dumps(config))
        smoke.git(env, 'add', '.', cwd=checkout)
        smoke.git(env, '-c', 'user.name=Runner Fixture', '-c', 'user.email=runner@example.invalid',
                  'commit', '-m', 'Verify coverage and annotations', cwd=checkout)
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD', cwd=checkout, credentials=smoke.auth(user, token))
        pipeline = call(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
        endpoint = f"{scope}/pipelines/{pipeline['id']}/jobs"
        for _ in range(2):
            pending = [job for job in call(endpoint) if job['status'] in {'pending', 'created'}]
            if not pending:
                break
            runner_command('run-single', '-r', label, '--max-builds', str(len(pending)),
                           '--wait-timeout', '45')
        jobs = call(endpoint)
        assert {job['name'] for job in jobs} == {*COVERAGE, 'annotations'}
        result = {}
        for job in jobs:
            kind, identifier = job['name'], job['id']
            job_path = f'{scope}/jobs/{identifier}'
            assert job['status'] == 'success', (kind, job['status'])
            status, trace = smoke.api(base, '/api/v4' + job_path + '/trace', 'Bearer ' + token)
            assert status == 200 and re.search(
                rb'Uploading artifacts as "' + kind.encode() + rb'".*201 Created', trace)
            upload, = [item for item in job['artifacts'] if item['file_type'] == kind]
            assert upload['file_format'] == 'gzip'
            download = f'/api/v4{job_path}/artifacts?file_type={kind}'
            code, payload = smoke.api(base, download, 'Bearer ' + token)
            public_code = smoke.api(base, download)[0]
            filename = upload['filename']
            if kind in COVERAGE:
                assert filename == kind + '-coverage.xml.gz'
                assert code == 200 and gzip.decompress(payload) == COVERAGE[kind]
                assert public_code == 404
                result[kind] = {'file': filename, 'owner_status': code, 'anon_status': public_code,
                                'payload_sha256': sha256(COVERAGE[kind]).hexdigest()}
                continue

            assert filename == 'gl-annotations.json.gz' and code == public_code == 400
            web = base + '/' + project['path_with_namespace'] + f'/-/jobs/{identifier}.json'
            expected = [{'name': name, 'data': data} for name, data in ANNOTATIONS.items()]
            with session.open(web, timeout=15) as response:
                assert json.load(response)['annotations'] == expected
            try:
                with request.urlopen(web, timeout=15) as response:
                    assert parse.urlsplit(response.geturl()).path == '/users/sign_in'
            except error.HTTPError as denied:
                assert denied.code in {401, 403, 404}
            call(job_path + '/artifacts', 'DELETE', expected=204)
            assert not any(item['file_type'] == kind for item in call(job_path)['artifacts'])
            with session.open(web, timeout=15) as response:
                assert json.load(response)['annotations'] == expected
            result[kind] = {'file': filename, 'raw_status': code, 'anon_web_denied': True,
                            'owner_web_annotation': expected, 'annotation_survives_delete': True}
        return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE. Set QA_USERNAME, QA_TOKEN and QA_PASSWORD.')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if not args.base and not os.getenv('FORGE_STOCK_ASSETS_DIR'):
        parser.error('set FORGE_STOCK_ASSETS_DIR to the pinned original job page asset package')
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    args.runner = args.runner.resolve()
    version = subprocess.check_output([args.runner, '--version'], text=True, timeout=15)
    assert re.search(r'^Version:\s+19\.6\.0$', version, re.MULTILINE)
    assert re.search(r'^Git revision:\s+9e4c6b50$', version, re.MULTILINE)
    with disposable_server(args.base, prefix='ci-report-artifacts-') as (root, env, base, user, token):
        evidence = exercise(args, root, env, base, user, token)
    args.output.write_text(json.dumps(evidence, indent=2, sort_keys=True) + '\n')
    print('PASS: Cobertura and JaCoCo downloads and structured job annotations')


if __name__ == '__main__':
    main()
