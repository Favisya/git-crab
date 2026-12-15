"""Compare branch deletion after real deployments on Forge and stock CE."""
import argparse
import json
from pathlib import Path
import time
from urllib.parse import urlencode, urlsplit
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

MARKER = b'branch-delete-deployment-ran'
EXPECTED = {
    'stopped_on_deleted_deploy_ref': 'stopped',
    'with_action_without_stop_job': 'available',
    'last_deployed_on_surviving_ref': 'available',
    'deployment_history_unchanged': True,
    'stopped_environment_timer_cleared': True,
    'rest_and_graphql_states_match': True,
}


def exercise(root, env, base, owner, token, args):
    label = 'branch-env-' + uuid4().hex[:8]
    doomed, survivor = 'to-delete', 'survivor'

    def call(path, method='GET', data=None, expected=200):
        code, body = api(base, token, path, method, data)
        assert code == expected, (method, path, code, expected)
        return body

    project = call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                         'initialize_with_readme': True,
                                         'auto_devops_enabled': False}, 201)
    project_id = project['id']
    full_path = project['path_with_namespace']
    scope = f'/projects/{project_id}'
    environments = scope + '/environments'
    remote = base + '/' + full_path + '.git'
    work = root / 'repo'
    auth = smoke.auth(owner, token)
    names = ('review/removed', 'review/action-only', 'review/redeployed')

    def details(name):
        rows = call(environments + '?' + urlencode({'name': name}))
        return call(environments + f"/{rows[0]['id']}") if rows else None

    def graphql_states():
        query = 'query($path: ID!) {project(fullPath:$path){environments{nodes{name state}}}}'
        request = Request(base + '/api/graphql', method='POST', headers={
            'PRIVATE-TOKEN': token, 'Content-Type': 'application/json'},
            data=json.dumps({'query': query, 'variables': {'path': full_path}}).encode())
        with urlopen(request, timeout=30) as response:
            result = json.load(response)
        return {row['name']: row['state'] for row in result['data']['project']['environments']['nodes']}

    try:
        smoke.git(env, 'init', '-b', doomed, work)
        config = {'default': {'tags': [label]}}
        for job, environment in zip(('removed', 'action_only', 'redeployed'), names, strict=True):
            config[job] = {
                'environment': {'name': environment, 'auto_stop_in': '2 hours'},
                'script': [f'echo {MARKER.decode()}'],
                'rules': [{'if': '$CI_COMMIT_BRANCH' if job == 'redeployed'
                                 else f'$CI_COMMIT_BRANCH == "{doomed}"'}],
            }
        (work / '.gitlab-ci.yml').write_text(json.dumps(config))
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Environment QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Deploy branch environments', cwd=work)
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + doomed, cwd=work, credentials=auth)
        run_job(root, env, base, token, project_id, doomed, label, args.runner,
                {'removed', 'action_only', 'redeployed'}, trace_marker=MARKER, pipeline_source='push')

        def deployed(name, ref):
            row = details(name)
            deployment = row['last_deployment'] if row else None
            return row if deployment and deployment['ref'] == ref and row['auto_stop_at'] else None

        before = {name: wait_for(lambda: deployed(name, doomed), f'{name} did not deploy') for name in names}
        action_id = before[names[1]]['id']
        call(environments + f'/{action_id}', 'PUT', {'auto_stop_setting': 'with_action'})
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + survivor, cwd=work, credentials=auth)
        run_job(root, env, base, token, project_id, survivor, label, args.runner,
                {'redeployed'}, trace_marker=MARKER, pipeline_source='push')
        before[names[2]] = wait_for(lambda: deployed(names[2], survivor), 'replacement deployment missing')
        assert all(row['state'] == 'available' for row in before.values())

        smoke.git(env, 'push', remote, '--delete', doomed, cwd=work, credentials=auth)
        call(scope + '/repository/branches/' + doomed, expected=404)
        deadline = time.monotonic() + 20
        while details(names[0])['state'] == 'available' and time.monotonic() < deadline:
            time.sleep(.4)
        after = {name: details(name) for name in names}
        rest = {name: row['state'] for name, row in after.items()}
        return {
            'stopped_on_deleted_deploy_ref': rest[names[0]],
            'with_action_without_stop_job': rest[names[1]],
            'last_deployed_on_surviving_ref': rest[names[2]],
            'deployment_history_unchanged': all(
                after[name]['last_deployment']['id'] == before[name]['last_deployment']['id'] for name in names),
            'stopped_environment_timer_cleared': after[names[0]]['auto_stop_at'] is None,
            'rest_and_graphql_states_match': graphql_states() == rest,
        }
    finally:
        if args.base:
            call(scope, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.base and urlsplit(args.base).hostname != '127.0.0.1':
        parser.error('stock CE must be a local test instance')
    if git(args.upstream, 'rev-parse', 'HEAD') != PIN:
        raise SystemExit('Expected the pinned GitLab FOSS checkout')
    with disposable_server(args.base, prefix='ci-environment-branch-delete-') as (root, env, base, owner, token):
        report = exercise(root, env, base, owner, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    assert report == EXPECTED, report
    print('PASS: deleting a deployed branch updates the same environments in REST and GraphQL')
