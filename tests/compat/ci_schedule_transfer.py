"""Compare schedule ownership, manual play and membership revocation with GitLab CE."""

import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke


def exercise(args, root, env, base, owner, token):
    label = 'schedule-transfer-' + uuid4().hex[:8]

    def call(path, method='GET', data=None, status=200, credential=token):
        observed, body = api(base, credential, path, method, data)
        assert observed == status, (method, path, observed, status)
        return body

    def deny(path, credential):
        status, _ = api(base, credential, path, 'POST')
        assert status in (403, 404), (path, status)
        return status

    with ExitStack() as cleanup:
        peer_name = label + '-peer'
        if args.base:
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
        original_owner_id = call('/user')['id']
        project = call('/projects', 'POST', {
            'name': label, 'visibility': 'private', 'default_branch': 'main', 'auto_devops_enabled': False,
            'initialize_with_readme': True,
        }, 201)
        scope = f"/projects/{project['id']}"
        cleanup.callback(call, scope, 'DELETE', status=202)
        membership = scope + f"/members/{peer['id']}"
        call(scope + '/members', 'POST', {'user_id': peer['id'], 'access_level': 20}, 201)

        work = root / 'checkout'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(json.dumps({
            'workflow': {'rules': [{'if': '$CI_PIPELINE_SOURCE == "schedule"'}]},
            'scheduled': {'tags': [label], 'script': [
                'test "$CI_PIPELINE_SOURCE" = schedule',
                'test -n "$QA_TRANSFER_MARKER"',
                'echo "schedule-identity=$QA_TRANSFER_MARKER:$GITLAB_USER_LOGIN"',
            ]},
        }))
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=CI Schedule QA', '-c', 'user.email=qa@example.test',
                  'commit', '-m', 'Add a schedule-only Runner job', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + label, cwd=work, credentials=smoke.auth(owner, token))
        wait_for(lambda: api(base, token, scope + '/repository/branches/' + label)[0] == 200,
                 'schedule ref is not visible')
        schedules = {}
        for kind in ('primary', 'revoked', 'recovered', 'valid'):
            item = call(scope + '/pipeline_schedules', 'POST', {
                'description': kind, 'ref': 'refs/heads/' + label, 'cron': '0 9 15 1 *', 'cron_timezone': 'UTC',
            }, 201)
            path = scope + f"/pipeline_schedules/{item['id']}"
            call(path + '/variables', 'POST', {'key': 'QA_TRANSFER_MARKER', 'value': kind}, 201)
            schedules[kind] = (path, item['next_run_at'])

        def verify_schedule(kind, expected_owner, active=True):
            path, next_run = schedules[kind]
            item = call(path)
            assert item['owner']['id'] == expected_owner and item['active'] is active, item
            assert item['next_run_at'] == next_run
            assert any(var['key'] == 'QA_TRANSFER_MARKER' and var['value'] == kind for var in item['variables'])

        def play(kind, credential, username):
            path, _ = schedules[kind]
            existing = {item['id'] for item in call(path + '/pipelines')}
            call(path + '/play', 'POST', status=201, credential=credential)
            wait_for(lambda: len(call(path + '/pipelines')) == len(existing) + 1, 'manual play did not start')
            fresh, = (item for item in call(path + '/pipelines') if item['id'] not in existing)
            assert fresh['sha'] == sha and fresh['source'] == 'schedule', fresh
            run_job(root, env, base, token, project['id'], label, label, args.runner, {'scheduled'},
                    trace_marker=f'schedule-identity={kind}:{username}'.encode(), pipeline_source='schedule')
            wait_for(lambda: call(scope + f"/pipelines/{fresh['id']}")['status'] == 'success',
                     'completed job did not update the pipeline status')

        primary, _ = schedules['primary']
        denials = {
            'reporter_play': deny(primary + '/play', peer_token),
            'reporter_take_ownership': deny(primary + '/take_ownership', peer_token),
        }
        assert call(primary + '/pipelines') == []
        call(membership, 'PUT', {'access_level': 30})
        denials['developer_take_ownership'] = deny(primary + '/take_ownership', peer_token)
        play('primary', peer_token, peer['username'])
        verify_schedule('primary', original_owner_id)

        call(membership, 'PUT', {'access_level': 40})
        for kind in ('primary', 'revoked', 'recovered'):
            path, _ = schedules[kind]
            call(path + '/take_ownership', 'POST', status=201, credential=peer_token)
            call(path + '/take_ownership', 'POST', status=200, credential=peer_token)
            verify_schedule(kind, peer['id'])
        play('primary', token, owner)
        verify_schedule('primary', peer['id'])

        call(membership, 'DELETE', status=204)
        revoked, _ = schedules['revoked']
        denials['revoked_play'] = deny(revoked + '/play', peer_token)
        denials['revoked_take_ownership'] = deny(revoked + '/take_ownership', peer_token)
        recovered, _ = schedules['recovered']
        wait_for(lambda: not call(recovered)['active'],
                 'authorization removal did not deactivate the untouched schedule')
        verify_schedule('recovered', peer['id'], active=False)
        verify_schedule('valid', original_owner_id)

        call(revoked + '/play', 'POST', status=201)
        wait_for(lambda: not call(revoked)['active'] or bool(call(revoked + '/pipelines')),
                 'accepted play was neither deactivated nor started')
        assert call(revoked + '/pipelines') == [], 'play used a schedule whose owner lost access'
        verify_schedule('revoked', peer['id'], active=False)
        call(revoked + '/take_ownership', 'POST', status=201)
        verify_schedule('revoked', original_owner_id, active=False)

        call(recovered + '/take_ownership', 'POST', status=201)
        verify_schedule('recovered', original_owner_id, active=False)
        call(recovered, 'PUT', {'active': True})
        verify_schedule('recovered', original_owner_id)
        play('recovered', token, owner)
        return {
            'denials': denials,
            'transfer_and_idempotent_status': [201, 200],
            'next_run_and_variables_survive_transfer': True,
            'revoked_owner_deactivates_schedule_without_pipeline': True,
            'untouched_schedule_deactivated_after_membership_revocation': True,
            'schedule_with_valid_owner_stays_active': True,
            'takeover_preserves_an_already_inactive_schedule': True,
            'runner_uses_playing_actor_before_transfer_after_transfer_and_after_recovery': True,
        }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    args.runner = args.runner.resolve()
    with disposable_server(args.base, prefix='forge-schedule-transfer-') as (root, env, base, owner, token):
        result = exercise(args, root, env, base, owner, token)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
