"""Compare automatic schedule deactivation after moving a private project."""

import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from uuid import uuid4

from ci_deployments import wait_for
from run import PIN, api, git, disposable_server, smoke


def exercise(root, env, base, owner, token, stock):
    label = 'schedule-move-' + uuid4().hex[:8]

    def call(path, method='GET', data=None, status=200, credential=token):
        observed, body = api(base, credential, path, method, data)
        assert observed == status, (method, path, observed, status)
        return body

    with ExitStack() as cleanup:
        peer_name = label + '-peer'
        if stock:
            peer = call('/users', 'POST', {
                'name': peer_name, 'username': peer_name, 'email': peer_name + '@example.test',
                'force_random_password': True, 'skip_confirmation': True,
            }, 201)
            cleanup.callback(call, f"/users/{peer['id']}?hard_delete=true", 'DELETE', status=204)
            peer_token = call(f"/users/{peer['id']}/personal_access_tokens", 'POST',
                              {'name': label, 'scopes': ['api']}, 201)['token']
            cleanup.callback(call, '/user', status=401, credential=peer_token)
            cleanup.callback(call, '/personal_access_tokens/self', 'DELETE', status=204, credential=peer_token)
        else:
            peer_token = smoke.run(smoke.BINARY, 'create-user', peer_name, env=env).stdout.decode().strip()
            peer = call('/user', credential=peer_token)
        assert call('/user', credential=peer_token)['id'] == peer['id']
        owner_id = call('/user')['id']

        def group(suffix):
            name = label + '-' + suffix
            item = call('/groups', 'POST', {'name': name, 'path': name, 'visibility': 'private'}, 201)
            if stock:
                cleanup.callback(call, f"/groups/{item['id']}", 'DELETE', status=202)
            return item

        source = group('source')
        target = group('target')
        call(f"/groups/{source['id']}/members", 'POST',
             {'user_id': peer['id'], 'access_level': 30}, 201)

        def project(suffix, preserve_direct):
            item = call('/projects', 'POST', {
                'name': label + '-' + suffix, 'namespace_id': source['id'], 'visibility': 'private',
                'initialize_with_readme': True, 'default_branch': 'main', 'auto_devops_enabled': False,
            }, 201)
            path = f"/projects/{item['id']}"
            cleanup.callback(call, path, 'DELETE', status=202)
            if preserve_direct:
                call(path + '/members', 'POST', {'user_id': peer['id'], 'access_level': 40}, 201)
            call(path + '/repository/branches', 'POST', {'branch': label, 'ref': 'main'}, 201)
            schedule = call(path + '/pipeline_schedules', 'POST', {
                'description': suffix, 'ref': 'refs/heads/' + label,
                'cron': '0 9 15 1 *', 'cron_timezone': 'UTC',
            }, 201, credential=peer_token)
            assert schedule['active'] and schedule['owner']['id'] == peer['id']
            remote = base + '/' + item['path_with_namespace'] + '.git'
            refs = smoke.git(env, 'ls-remote', remote, f'refs/heads/{label}',
                             credentials=smoke.auth(owner, token), cwd=root).stdout
            assert refs
            return path, f"{path}/pipeline_schedules/{schedule['id']}", schedule, refs

        lost = project('inherited', False)
        kept = project('direct', True)
        for path, _, _, refs in (lost, kept):
            call(path + '/transfer', 'PUT', {'namespace': str(target['id'])})

            def moved():
                item = call(path)
                return item if item['namespace']['id'] == target['id'] else None

            result = wait_for(moved, 'project did not arrive in the destination group', timeout=60)
            assert result['visibility'] == 'private'
            remote = base + '/' + result['path_with_namespace'] + '.git'
            assert smoke.git(env, 'ls-remote', remote, f'refs/heads/{label}',
                             credentials=smoke.auth(owner, token), cwd=root).stdout == refs

        lost_path, lost_schedule, before, _ = lost
        wait_for(lambda: api(base, peer_token, lost_path)[0] == 404,
                 'inherited project access was not revoked', timeout=45)
        wait_for(lambda: not call(lost_schedule)['active'],
                 'schedule remained active after the transfer removed owner access', timeout=45)
        disabled = call(lost_schedule)
        assert disabled['owner']['id'] == peer['id']
        assert disabled['next_run_at'] == before['next_run_at']
        assert call(lost_schedule + '/pipelines') == []

        kept_path, kept_schedule, before, _ = kept
        assert call(kept_path, credential=peer_token)['id'] == int(kept_path.rsplit('/', 1)[-1])
        retained = call(kept_schedule)
        assert retained['active'] and retained['owner']['id'] == peer['id']
        assert retained['next_run_at'] == before['next_run_at']
        assert call(kept_schedule + '/pipelines') == []

        recovered = call(lost_schedule + '/take_ownership', 'POST', status=201)
        assert not recovered['active'] and recovered['owner']['id'] == owner_id
        assert call(lost_schedule, 'PUT', {'active': True})['active']
        return {
            'transfer_removes_inherited_project_access': True,
            'untouched_schedule_deactivated_without_pipeline': True,
            'deactivation_preserves_owner_and_next_run': True,
            'direct_membership_and_active_schedule_survive_transfer': True,
            'branch_preserved_at_destination': True,
            'new_owner_can_take_over_and_reactivate': True,
        }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--upstream', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='forge-schedule-project-transfer-') as (root, env, base, owner, token):
        result = exercise(root, env, base, owner, token, bool(args.base))
    args.output.write_text(json.dumps(result, indent=2) + '\n')
