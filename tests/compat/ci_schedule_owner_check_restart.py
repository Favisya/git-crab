"""Verify queued schedule owner checks survive a Forge restart."""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import subprocess
import tempfile
from uuid import uuid4

from ci_deployments import wait_for
from run import api, smoke


@contextmanager
def lock_schedule(db, env, number):
    with subprocess.Popen(['psql', '-XqAt', '-v', 'ON_ERROR_STOP=1', db], env=env,
                          text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as lock:
        lock.stdin.write("BEGIN;\nSELECT id FROM ci_pipeline_schedules "
                         f"WHERE id={int(number)} FOR UPDATE;\n")
        lock.stdin.flush()
        assert int(lock.stdout.readline()) == number

        def release():
            lock.stdin.write("ROLLBACK;\n\\q\n")
            lock.stdin.flush()
            assert lock.wait(timeout=5) == 0

        yield release


def exercise(root, env):
    owner, peer = 'schedule-restart-owner', 'schedule-restart-peer'
    label = 'schedule-check-' + uuid4().hex[:8]
    with smoke.cluster(root, env) as db:
        env['DATABASE_URL'] = db
        token = smoke.run(smoke.BINARY, 'create-user', owner, env=env).stdout.decode().strip()
        peer_token = smoke.run(smoke.BINARY, 'create-user', peer, env=env).stdout.decode().strip()

        def call(base, path, method='GET', body=None, expected=200, credential=token):
            status, payload = api(base, credential, path, method, body)
            assert status == expected, (method, path, status, expected)
            return payload

        def sql(query):
            return smoke.run('psql', '-XqAt', '-v', 'ON_ERROR_STOP=1', db, '-c', query,
                             env=env).stdout.decode().splitlines()

        with smoke.application(root, env) as base:
            peer_id = call(base, '/user', credential=peer_token)['id']
            owner_id = call(base, '/user')['id']
            group = call(base, '/groups', 'POST',
                         {'name': label, 'path': label, 'visibility': 'private'}, 201)
            call(base, f"/groups/{group['id']}/members", 'POST',
                 {'user_id': peer_id, 'access_level': 40}, 201)

            def project(suffix):
                return call(base, '/projects', 'POST', {
                    'name': label + '-' + suffix, 'namespace_id': group['id'],
                    'initialize_with_readme': True, 'default_branch': 'main', 'visibility': 'private',
                }, 201)

            inherited = project('inherit')
            retained = project('direct')
            call(base, f"/projects/{retained['id']}/members", 'POST',
                 {'user_id': peer_id, 'access_level': 40}, 201)

            def schedule(project, name):
                path = f"/projects/{project['id']}/pipeline_schedules"
                item = call(base, path, 'POST', {
                    'description': name, 'ref': 'refs/heads/main', 'cron': '0 9 15 1 *',
                    'cron_timezone': 'UTC',
                }, 201)
                path += f"/{item['id']}"
                moved = call(base, path + '/take_ownership', 'POST',
                             expected=201, credential=peer_token)
                assert moved['owner']['id'] == peer_id
                return path, item

            revoked_path, revoked = schedule(inherited, 'revoked')
            transferred_path, transferred = schedule(inherited, 'transferred')
            retained_path, kept = schedule(retained, 'retained')

        # Commit fixture-only changes while the server is stopped, so work cannot
        # be consumed until a new server process starts.
        assert sql(f"DELETE FROM group_members WHERE namespace_id={int(group['id'])} AND username='{peer}' "
                   "RETURNING username") == [peer]
        assert sql(f"UPDATE ci_pipeline_schedules SET owner='{owner}' "
                   f"WHERE id={int(transferred['id'])} AND owner='{peer}' "
                   "RETURNING owner") == [owner]
        pending_query = f"SELECT queued_at FROM ci_schedule_owner_checks WHERE owner='{peer}'"
        pending = sql(pending_query)
        assert len(pending) == 1
        assert sql(f"SELECT active FROM ci_pipeline_schedules WHERE id={int(revoked['id'])}") == ['t']

        with lock_schedule(db, env, revoked['id']) as release, smoke.application(root, env) as base:
            def skipped():
                entry = sql(pending_query)
                assert entry, 'worker discarded the pending owner while the schedule was locked'
                return entry != pending

            wait_for(skipped, 'restarted worker did not record a skipped claim')
            assert sql(f"SELECT active FROM ci_pipeline_schedules WHERE id={int(revoked['id'])}") == ['t']
            release()
            wait_for(lambda: not call(base, revoked_path)['active'],
                     'restarted worker did not deactivate the inherited schedule')
            row = call(base, revoked_path)
            assert row['owner']['id'] == peer_id and row['next_run_at'] == revoked['next_run_at']
            assert call(base, revoked_path + '/pipelines') == []
            for path, previous, expected_owner in (
                (transferred_path, transferred, owner_id), (retained_path, kept, peer_id),
            ):
                row = call(base, path)
                assert row['active'] and row['owner']['id'] == expected_owner
                assert row['next_run_at'] == previous['next_run_at']
            assert sql(pending_query) == []
    return {
        'queued_group_revocation_survives_server_restart': True,
        'deactivated_schedule_preserves_next_run_without_launching': True,
        'locked_schedule_is_retried_after_restart': True,
        'valid_direct_role_preserves_active_schedule': True,
        'transfer_before_queue_drain_preserves_active_schedule': True,
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='forge-schedule-owner-check-') as directory:
        result = exercise(Path(directory), os.environ.copy())
    args.output.write_text(json.dumps(result, indent=2) + '\n')
