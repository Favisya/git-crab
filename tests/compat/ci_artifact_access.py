"""Compare access rules for Runner archives on a disposable private CE project."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import time
from urllib.error import HTTPError
from urllib.parse import quote, urlencode
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_rules import run_job
from run import api, disposable_server, smoke

RULES = {
    'everyone': ('access: all', 10),
    'developers': ('access: developer', 30),
    'maintainers': ('access: maintainer', 40),
    'no_users': ('access: none', 100),
    'legacy_open': ('public: true', 10),
    'legacy_private': ('public: false', 30),
}


def exercise(root, env, base, username, token, args):
    label = 'artifact-access-' + uuid4().hex[:8]
    marker = 'artifact-access-runner-verified'

    def call(path, method='GET', data=None, expected=200, credential=token):
        status, body = api(base, credential, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    project = (call('/projects/' + quote(args.project, safe='')) if args.project else
               call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                          'initialize_with_readme': True}, 201))
    assert project['visibility'] == 'private'
    project_id = project['id']
    scope = f'/projects/{project_id}'
    peer = (env['QA_PEER_TOKEN'] if args.base else
            smoke.run(smoke.BINARY, 'create-user', 'access-peer', env=env).stdout.decode().strip())
    peer_id = call('/user', credential=peer)['id']
    member = scope + f'/members/{peer_id}'
    call(member, expected=404)
    remote = base + '/' + project['path_with_namespace'] + '.git'
    work = root / 'repo'
    smoke.git(env, 'init', '-b', 'main', work)

    def fetch(path, credential, conditional=False):
        headers = {'PRIVATE-TOKEN': credential}
        if conditional:
            headers['If-None-Match'] = '*'
        req = Request(base + '/api/v4' + path, headers=headers)
        try:
            with urlopen(req, timeout=15) as response:
                return response.status, response.headers.get('ETag'), response.read()
        except HTTPError as error:
            return error.code, error.headers.get('ETag'), error.read()

    def paths(job, name):
        direct = scope + f'/jobs/{job}/artifacts'
        by_ref = scope + '/jobs/artifacts/' + label
        query = '?' + urlencode({'job': name})
        return [
            direct, direct + f'/{name}.txt', direct + '/tree',
            by_ref + '/download' + query, by_ref + f'/raw/{name}.txt' + query,
        ]

    duplicates = '''
sample:
  script: echo validation
  artifacts:
    paths: [sample.txt]
    public: false
    access: all
'''
    lint = call(scope + '/ci/lint', 'POST', {'content': duplicates})
    assert not lint['valid'] and lint['errors']

    yaml = 'stages: [build, test]\n'
    for name, (key, _) in RULES.items():
        yaml += f'''
{name}:
  stage: build
  tags: [{label}]
  script:
    - echo {name} > {name}.txt
    - echo {marker}
  artifacts:
    paths: [{name}.txt]
    {key}
'''
    yaml += f'''
consume:
  stage: test
  tags: [{label}]
  dependencies: [no_users]
  script:
    - test "$(cat no_users.txt)" = no_users
    - echo {marker}
'''
    (work / '.gitlab-ci.yml').write_text(yaml)
    smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
    smoke.git(env, '-c', 'user.name=Artifact Access QA', '-c', 'user.email=ci@example.invalid',
              'commit', '-m', 'Scoped Runner artifact fixture', cwd=work)
    with ExitStack() as cleanup:
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + label, cwd=work,
                  credentials=smoke.auth(username, token))
        cleanup.callback(call, scope + '/repository/branches/' + label, 'DELETE', expected=204)
        assert run_job(root, env, base, token, project_id, label, label, args.runner,
                       set(RULES) | {'consume'}, trace_marker=marker.encode())
        pipeline, = call(scope + '/pipelines?' + urlencode({'ref': label, 'source': 'push'}))
        path = scope + f"/pipelines/{pipeline['id']}"
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline and call(path)['status'] != 'success':
            time.sleep(.25)
        assert call(path)['status'] == 'success'
        jobs = {job['name']: job['id'] for job in call(path + '/jobs')}
        for name in RULES:
            cleanup.callback(call, scope + f"/jobs/{jobs[name]}/artifacts", 'DELETE', expected=204)

        def verify(level, credential):
            for name, (_, minimum) in RULES.items():
                expected = 200 if level >= minimum else 403
                for resource in paths(jobs[name], name):
                    status, etag, _ = fetch(resource, credential)
                    assert status == expected, (name, level, resource, status)
                    if expected == 403:
                        assert etag is None, (name, level, resource)
                    if name == 'maintainers' and expected == 403 and '/tree' not in resource:
                        denied, etag, _ = fetch(resource, credential, conditional=True)
                        assert (denied, etag) == (403, None), (level, resource, denied, etag)

        assert fetch(paths(jobs['everyone'], 'everyone')[0], peer)[0] == 404
        call(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 20}, expected=201)
        cleanup.callback(call, member, 'DELETE', expected=204)
        verify(20, peer)
        call(member, 'PUT', {'access_level': 30})
        verify(30, peer)
        call(member, 'PUT', {'access_level': 40})
        verify(40, peer)
        verify(50, token)

        retry = call(scope + f"/jobs/{jobs['maintainers']}/retry", 'POST', expected=201)
        assert run_job(root, env, base, token, project_id, label, label, args.runner,
                       trace_marker=marker.encode())
        retried = scope + f"/jobs/{retry['id']}/artifacts"
        cleanup.callback(call, retried, 'DELETE', expected=204)
        assert fetch(retried, peer)[0] == 200
        call(member, 'PUT', {'access_level': 30})
        assert fetch(retried, peer, conditional=True)[:2] == (403, None)

    return {
        'mutually_exclusive_public_and_access_rejected_by_lint': True,
        'access_all_developer_maintainer_none_and_legacy_public_match': True,
        'reporter_developer_maintainer_owner_and_private_outsider_match': True,
        'archive_member_tree_and_by_ref_share_policy': True,
        'conditional_request_cannot_override_artifact_permissions': True,
        'runner_can_download_declared_private_dependency': True,
        'retry_preserves_artifact_policy': True,
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--project', help='Disposable private CE project')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.base and not args.project:
        parser.error('provide a disposable private CE project')
    with disposable_server(args.base, prefix='forge-artifact-access-') as (root, env, base, owner, token):
        report = exercise(root, env, base, owner, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: archive access, conditional downloads, job dependencies and retry')
