"""Compare issue-close callbacks from real Git pushes and merge requests."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
from uuid import UUID, uuid4

from ci_deployments import wait_for
from ci_pipeline_webhooks import run_fixture
from run import api, smoke


def exercise(args, root, env, base, owner, token, callback, events, schema):
    name = 'auto-issue-hook-' + uuid4().hex[:8]
    project_status, project = api(base, token, '/projects', 'POST', {'name': name, 'visibility': 'private'})
    assert project_status == 201
    prefix = f"/projects/{project['id']}"

    def rest(path, method='GET', data=None, expected=200, credential=token):
        code, result = api(base, credential, prefix + path, method, data)
        assert code == expected, (method, path, code, expected)
        return result

    def issue_path(issue):
        return f"/issues/{issue['iid']}"

    create_hooks = (
        ('issue', 'issues_events', '/issue'),
        ('confidential_issue', 'confidential_issues_events', '/confidential-issue'),
    )
    work = root / 'repo'
    remote = base + '/' + project['path_with_namespace'] + '.git'
    owner_auth = smoke.auth(owner, token)
    history, secrets = {}, {}
    replays = 0
    closer_token = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'issue-closer', env=env).stdout.decode().strip()

    def commit(file, message):
        (work / file).write_text(message + '\n')
        smoke.git(env, 'add', file, cwd=work)
        smoke.git(env, '-c', 'user.name=Commit Author', '-c', 'user.email=commit@example.invalid',
                  'commit', '-m', message, cwd=work)

    def rows(kind, issue):
        return [row for row in rest(history[kind])
                if row['request_data']['object_attributes']['iid'] == issue['iid']
                and row['request_data']['object_attributes']['action'] == 'close']

    def callbacks(issue):
        return [(headers, data) for headers, data, status in events()
                if data['object_attributes']['iid'] == issue['iid']
                and data['object_attributes']['action'] == 'close' and status == 200]

    def compare_closure(kind, issue):
        nonlocal replays
        closed = wait_for(lambda: current if (current := rest(issue_path(issue)))['state'] == 'closed' else None,
                          f'issue {issue["iid"]} did not close', timeout=60)
        assert closed['closed_by']['id'] == closer['id'], closed['closed_by']
        original, = wait_for(lambda: rows(kind, issue), f'closure history for issue {issue["iid"]} is missing')
        assert original['trigger'] == kind + '_hooks'
        assert original['request_headers']['X-Gitlab-Token'] == '[REDACTED]'
        if original['response_status'] == 'internal error' and args.ce_history:
            reply = rest(history[kind] + f"/{original['id']}/resend", 'POST', expected=201)
            assert reply == {'response_status': 200}
            replays += 1
        else:
            assert original['response_status'] == '200'
        (headers, payload), = wait_for(lambda: callbacks(issue), 'close callback was not delivered')
        headers = {key.lower(): value for key, value in headers.items()}
        assert headers['x-gitlab-token'] == secrets[kind]
        assert headers['x-gitlab-event'] == ('Issue Hook' if kind == 'issue' else 'Confidential Issue Hook')
        key = original['request_headers']['Idempotency-Key']
        assert headers['webhook-id'] == headers['idempotency-key'] == str(UUID(key))
        assert payload['object_kind'] == 'issue' and payload['event_type'] == kind
        assert payload['project']['id'] == project['id']
        assert payload['project']['path_with_namespace'] == project['path_with_namespace']
        assert payload['user']['id'] == closer['id'] and payload['user']['username'] == closer['username']
        attrs = payload['object_attributes']
        assert attrs['author_id'] == creator['id'] and attrs['author_id'] != payload['user']['id']
        for field in ('id', 'iid', 'title', 'description', 'state', 'confidential'):
            assert attrs[field] == closed[field], (field, attrs[field], closed[field])
        assert attrs['state_id'] == 2 and attrs['url'] == closed['web_url']
        assert payload['changes']['state_id'] == {'previous': 1, 'current': 2}
        assert payload['changes']['closed_at']['previous'] is None
        assert payload['changes']['closed_at']['current'] == attrs['closed_at']
        other = 'confidential_issue' if kind == 'issue' else 'issue'
        assert rows(other, issue) == []

    try:
        code, creator = api(base, token, '/user')
        assert code == 200
        code, closer = api(base, closer_token, '/user')
        assert code == 200 and closer['id'] != creator['id']
        closer_auth = smoke.auth(closer['username'], closer_token)
        rest('/members', 'POST', {'user_id': closer['id'], 'access_level': 40}, 201)
        smoke.git(env, 'init', '-b', 'main', work)
        commit('initial.txt', 'Initial revision')
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', cwd=work, credentials=owner_auth)
        wait_for(lambda: rest('')['default_branch'] == 'main', 'main was not selected as the default branch')

        groups = {}
        for source in ('push', 'merge'):
            groups[source] = {}
            for kind, _, _ in create_hooks:
                groups[source][kind] = rest('/issues', 'POST', {
                    'title': f'{source} {kind}', 'description': 'Fixture issue description',
                    'confidential': kind == 'confidential_issue',
                }, 201)

        for kind, flag, path in create_hooks:
            secrets[kind] = uuid4().hex
            hook = rest('/hooks', 'POST', {'url': callback + path, 'token': secrets[kind],
                        'push_events': False, flag: True}, 201)
            schema.validate(hook)
            history[kind] = f"/hooks/{hook['id']}/events"
            assert hook[flag] is True and rest(history[kind]) == []

        push_clauses = '\n\n'.join(f'Closes #{issue["iid"]}' for issue in groups['push'].values())
        smoke.git(env, 'switch', '-c', 'non-default-probe', cwd=work)
        commit('branch-probe.txt', 'Non-default branch probe\n\n' + push_clauses)
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/non-default-probe', cwd=work, credentials=closer_auth)
        assert all(rest(issue_path(issue))['state'] == 'opened' for issue in groups['push'].values())
        smoke.git(env, 'switch', 'main', cwd=work)
        commit('push.txt', 'Close via Git push\n\n' + push_clauses)
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', cwd=work, credentials=closer_auth)
        for kind, issue in groups['push'].items():
            compare_closure(kind, issue)
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', cwd=work, credentials=closer_auth)

        smoke.git(env, 'switch', '-c', 'merge-probe', cwd=work)
        commit('merge.txt', 'Merge proposal without issue references in the commit')
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/merge-probe', cwd=work, credentials=owner_auth)
        merge_clauses = '\n\n'.join(f'Closes #{issue["iid"]}' for issue in groups['merge'].values())
        proposal = rest('/merge_requests', 'POST', {'title': 'Close via merge request', 'description': merge_clauses,
                        'source_branch': 'merge-probe', 'target_branch': 'main'}, 201)
        mr = f"/merge_requests/{proposal['iid']}"
        if args.base:
            wait_for(lambda: rest(mr)['detailed_merge_status'] == 'mergeable', 'CE did not prepare the merge request')
        endpoint = prefix + mr + '/merge'
        acceptance = {'sha': proposal['sha']}
        if args.base:
            merged = rest(mr + '/merge', 'PUT', acceptance, credential=closer_token)
            assert merged['state'] == 'merged'
        else:
            with ThreadPoolExecutor(max_workers=2) as executor:
                attempts = [executor.submit(api, base, closer_token, endpoint, 'PUT', acceptance) for _ in range(2)]
                assert all(attempt.result()[0] == 200 for attempt in attempts)
        for kind, issue in groups['merge'].items():
            compare_closure(kind, issue)

        for group in groups.values():
            for kind, issue in group.items():
                prior = rows(kind, issue)
                assert len(prior) == 1 + int(args.ce_history and prior[-1]['response_status'] == 'internal error')
                assert len({row['request_headers']['Idempotency-Key'] for row in prior}) == 1
                reopened = rest(issue_path(issue), 'PUT', {'state_event': 'reopen'})
                assert reopened['state'] == 'opened'

        if not args.base:
            assert api(base, token, endpoint, 'PUT', acceptance)[0] == 200
            assert rest(mr + '/closes_issues')
            assert rest(mr + '/closes_issues')
        for group in groups.values():
            for kind, issue in group.items():
                assert rest(issue_path(issue))['state'] == 'opened'
                assert len(callbacks(issue)) == 1
                assert len({row['request_headers']['Idempotency-Key'] for row in rows(kind, issue)}) == 1

        if not args.base:
            recovery = rest('/issues', 'POST', {
                'title': 'Recovery issue', 'description': 'Transactional failure fixture',
            }, 201)
            smoke.git(env, 'fetch', remote, 'refs/heads/main', cwd=work, credentials=owner_auth)
            smoke.git(env, 'switch', '-c', 'recovery-probe', 'FETCH_HEAD', cwd=work)
            commit('recovery.txt', 'Recovery proposal')
            smoke.git(env, 'push', remote, 'HEAD:refs/heads/recovery-probe', cwd=work, credentials=owner_auth)
            proposal = rest('/merge_requests', 'POST', {
                'title': 'Recover after an outbox failure', 'description': f'Closes #{recovery["iid"]}',
                'source_branch': 'recovery-probe', 'target_branch': 'main',
            }, 201)
            recovery_mr = f"/merge_requests/{proposal['iid']}"
            database = env['DATABASE_URL']
            smoke.run('psql', database, '-v', 'ON_ERROR_STOP=1', '-c', """
                CREATE FUNCTION fixture_abort_issue_hook() RETURNS trigger LANGUAGE plpgsql AS $$
                BEGIN
                    IF NEW.payload #>> '{object_attributes,action}' = 'close'
                       AND NEW.payload #>> '{object_attributes,title}' = 'Recovery issue' THEN
                        RAISE EXCEPTION 'fixture interrupts outbox insert';
                    END IF;
                    RETURN NEW;
                END $$;
                CREATE TRIGGER fixture_abort_issue_hook BEFORE INSERT ON pipeline_webhook_deliveries
                FOR EACH ROW EXECUTE FUNCTION fixture_abort_issue_hook();
            """, env=env)
            try:
                rest(recovery_mr + '/merge', 'PUT', {'sha': proposal['sha']}, 500, closer_token)
                assert rest(recovery_mr)['state'] == 'merged'
                assert rest(issue_path(recovery))['state'] == 'opened'
                assert rows('issue', recovery) == []
            finally:
                smoke.run('psql', database, '-v', 'ON_ERROR_STOP=1', '-c',
                          'DROP TRIGGER fixture_abort_issue_hook ON pipeline_webhook_deliveries; '
                          'DROP FUNCTION fixture_abort_issue_hook();', env=env)
            rest(recovery_mr + '/merge', 'PUT', {'sha': proposal['sha']})
            compare_closure('issue', recovery)
            assert len(rows('issue', recovery)) == 1

        return {'default_branch_push_and_merge_close_ordinary_and_confidential_issues': True,
                'actor_is_pusher_or_merger_not_issue_or_commit_author': True,
                'exact_state_and_closed_at_transition_matches_issue': True,
                'confidential_and_ordinary_subscriptions_are_isolated': True,
                'already_handled_operations_leave_reopened_issues_open': True,
                'concurrent_acceptance_and_closing_links_reads_are_idempotent': True if not args.base else None,
                'outbox_failure_rolls_back_issue_and_retry_preserves_original_merger': True if not args.base else None,
                'stock_events_replayed_after_local_policy_denial': replays}
    finally:
        rest('', 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with owner and peer credentials')
    parser.add_argument('--container', help='Dedicated CE container for the scoped callback allowlist')
    parser.add_argument('--callback-host', default='127.0.0.1')
    parser.add_argument('--ce-inline', action='store_true', help='Relay callbacks via the CE container loopback')
    parser.add_argument('--ce-history', action='store_true', help='Replay stock worker history if direct delivery is blocked')
    for name in ('upstream', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    assert not args.ce_history or args.base
    result = run_fixture(args, exercise, retry=False, paths=('/issue', '/confidential-issue'))
    args.output.write_text(json.dumps(result, indent=2) + '\n')
