"""Play an environment cleanup job after an authenticated Git branch deletion."""
import argparse
import json
from pathlib import Path
import time
from urllib.parse import urlencode, urlsplit
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

DEPLOY_MARKER = b'branch-stop-deploy-ran'
STOP_MARKER = b'branch-stop-cleanup-ran'
EXPECTED = {
    'reporter_cannot_delete_branch_or_queue_stop': True,
    'developer_branch_delete_queues_stop': True,
    'successful_stop_runs_after_ref_is_gone': True,
    'stop_preserves_deployment_actor': True,
    'stopped_environment_expiry_cleared': True,
    'newer_deployment_on_surviving_ref_untouched': True,
}


def exercise(root, env, base, owner, token, args):
    label = 'branch-stop-' + uuid4().hex[:8]
    doomed, survivor = 'to-delete', 'survivor'

    def call(path, method='GET', data=None, expected=200, credential=token):
        code, body = api(base, credential, path, method, data)
        assert code == expected, (method, path, code, expected)
        return body

    project = call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                         'initialize_with_readme': True,
                                         'auto_devops_enabled': False}, 201)
    project_id = project['id']
    scope = f'/projects/{project_id}'
    remote = base + '/' + project['path_with_namespace'] + '.git'
    work = root / 'repo'
    owner_auth = smoke.auth(owner, token)
    peer_token = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'branch-stop-peer', env=env).stdout.decode().strip()
    peer = call('/user', credential=peer_token)
    peer_auth = smoke.auth(peer['username'], peer_token)
    target = scope + '/environments'

    def details(name):
        rows = call(target + '?' + urlencode({'name': 'review/' + name}))
        return call(target + f"/{rows[0]['id']}") if rows else None

    def deployed(name, branch):
        row = details(name)
        deployment = row['last_deployment'] if row else None
        return row if deployment and deployment['ref'] == branch and row['auto_stop_at'] else None

    def jobs(branch):
        query = urlencode({'ref': branch, 'source': 'push'})
        pipeline, = call(scope + '/pipelines?' + query)
        return {job['name']: job for job in call(scope + f"/pipelines/{pipeline['id']}/jobs")}

    try:
        call(scope + '/members', 'POST', {'user_id': peer['id'], 'access_level': 20}, 201)
        smoke.git(env, 'init', '-b', doomed, work)
        config = {'default': {'tags': [label]}, 'stages': ['deploy', 'cleanup']}
        for name in ('active', 'redeployed'):
            rules = [{'if': f'$CI_COMMIT_BRANCH == "{doomed}"' if name == 'active' else '$CI_COMMIT_BRANCH'}]
            config[f'deploy_{name}'] = {
                'stage': 'deploy', 'rules': rules,
                'environment': {'name': f'review/{name}', 'on_stop': f'cleanup_{name}', 'auto_stop_in': '2 hours'},
                'script': [f'echo {DEPLOY_MARKER.decode()}'],
            }
            config[f'cleanup_{name}'] = {
                'stage': 'cleanup', 'rules': [rules[0] | {'when': 'manual', 'allow_failure': True}],
                'environment': {'name': f'review/{name}', 'action': 'stop'},
                'variables': {'GIT_STRATEGY': 'none'},
                'script': ['test "$CI_ENVIRONMENT_ACTION" = stop',
                           f'test "$GITLAB_USER_LOGIN" = "{owner}"', f'echo {STOP_MARKER.decode()}'],
            }
        (work / '.gitlab-ci.yml').write_text(json.dumps(config))
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Environment QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Deploy and clean up branch environments', cwd=work)
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + doomed, cwd=work, credentials=owner_auth)
        run_job(root, env, base, token, project_id, doomed, label, args.runner,
                {'deploy_active', 'deploy_redeployed'}, trace_marker=DEPLOY_MARKER, pipeline_source='push')
        active = wait_for(lambda: deployed('active', doomed), 'active environment did not deploy')
        call(target + f"/{active['id']}", 'PUT', {'auto_stop_setting': 'with_action'})
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + survivor, cwd=work, credentials=owner_auth)
        run_job(root, env, base, token, project_id, survivor, label, args.runner,
                {'deploy_redeployed'}, trace_marker=DEPLOY_MARKER, pipeline_source='push')
        latest = wait_for(lambda: deployed('redeployed', survivor), 'newer deployment did not finish')
        assert jobs(doomed)['cleanup_active']['status'] == 'manual'
        rejected = smoke.git(env, 'push', remote, '--delete', doomed, cwd=work,
                             credentials=peer_auth, check=False)
        assert rejected.returncode != 0
        branch_path = scope + '/repository/branches/' + doomed
        call(branch_path)
        assert details('active')['state'] == 'available' and jobs(doomed)['cleanup_active']['status'] == 'manual'
        call(scope + f"/members/{peer['id']}", 'PUT', {'access_level': 30})
        smoke.git(env, 'push', remote, '--delete', doomed, cwd=work, credentials=peer_auth)
        call(branch_path, expected=404)
        deadline = time.monotonic() + 20
        while jobs(doomed)['cleanup_active']['status'] == 'manual' and time.monotonic() < deadline:
            time.sleep(.4)
        queued = jobs(doomed)['cleanup_active']['status'] == 'pending' and details('active')['state'] == 'stopping'
        completed = preserved = expiry_cleared = False
        if queued:
            run_job(root, env, base, token, project_id, doomed, label, args.runner,
                    {'cleanup_active'}, trace_marker=STOP_MARKER, pipeline_source='push')
            job = jobs(doomed)['cleanup_active']
            completed = job['status'] == 'success'
            preserved = job['user']['username'] == owner
            stopped = wait_for(lambda: details('active')['state'] == 'stopped', 'cleanup did not stop environment')
            expiry_cleared = stopped and details('active')['auto_stop_at'] is None
        still_live = details('redeployed')
        return {
            'reporter_cannot_delete_branch_or_queue_stop': True,
            'developer_branch_delete_queues_stop': queued,
            'successful_stop_runs_after_ref_is_gone': completed,
            'stop_preserves_deployment_actor': preserved,
            'stopped_environment_expiry_cleared': expiry_cleared,
            'newer_deployment_on_surviving_ref_untouched': (
                still_live['state'] == 'available' and still_live['last_deployment']['id'] == latest['last_deployment']['id']
                and jobs(doomed)['cleanup_redeployed']['status'] == 'manual'
                and jobs(survivor)['cleanup_redeployed']['status'] == 'manual'),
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
    with disposable_server(args.base, prefix='ci-environment-branch-stop-') as (root, env, base, owner, token):
        report = exercise(root, env, base, owner, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    assert report == EXPECTED, report
    print('PASS: Runner executes branch-deletion stop action and preserves the deployment actor')
