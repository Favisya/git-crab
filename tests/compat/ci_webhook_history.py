"""Compare project webhook event history with the pinned CE release and official Runner."""
import argparse
from datetime import datetime
import json
from pathlib import Path
from uuid import uuid4

from ci_deployments import wait_for
from ci_pipeline_webhooks import execute_ce_hook, run_fixture
from ci_rules import run_job
from run import api, smoke


RESPONSE = ('réponse validée\n' * 700).encode()


def exercise(args, root, env, base, owner, token, callback, events, schema):
    label = 'pipeline-hook-history-' + uuid4().hex[:8]
    legacy = uuid4().hex
    reference_key = str(uuid4())

    def rest(path, method='GET', data=None, expected=200, credential=token):
        code, body = api(base, credential, path, method, data)
        assert code == expected, (method, path, code, expected)
        return body

    peer = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'history-peer', env=env).stdout.decode().strip()
    project = rest('/projects', 'POST', {'name': label, 'visibility': 'private', 'auto_devops_enabled': False}, 201)
    scope = f"/projects/{project['id']}"
    hooks = scope + '/hooks'
    work = root / 'repo'
    try:
        peer_id = rest('/user', credential=peer)['id']
        rest(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 30}, 201)
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(f"""workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
history_job:
  tags: ['{label}']
  script: echo webhook-history-runner
""")
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Webhook QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Check webhook event history', cwd=work)
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', cwd=work, credentials=smoke.auth(owner, token))
        wait_for(lambda: api(base, token, scope + '/repository/branches/main')[0] == 200,
                 'webhook fixture branch did not become visible')

        hook = rest(hooks, 'POST', {'url': callback + '/pipeline', 'token': legacy,
                    'pipeline_events': True, 'push_events': False}, 201)
        schema.validate(hook)
        history = hooks + f"/{hook['id']}/events"
        assert rest(history) == []
        rest(history, expected=403, credential=peer)

        pipeline = rest(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
        run_job(root, env, base, token, project['id'], 'main', label, args.runner, {'history_job'},
                trace_marker=b'webhook-history-runner', pipeline_source='api')
        wait_for(lambda: rest(scope + f"/pipelines/{pipeline['id']}")['status'] == 'success',
                 'history fixture pipeline did not succeed')
        if args.ce_inline:
            execute_ce_hook(args.container, callback, hook, pipeline, expected_http=503, event_key=reference_key)

        def completed(rows):
            return [row for row in rows if row['request_data']['object_attributes']['id'] == pipeline['id']
                    and row['request_data']['object_attributes']['status'] == 'success'
                    and (not args.ce_inline or row['request_headers']['Idempotency-Key'] == reference_key)]

        def original_delivery():
            return next((row for row in completed(rest(history)) if row['response_status'] == '503'), None)

        original = wait_for(original_delivery, 'the failed delivery must be recorded')
        assert rest(history + f"/{original['id']}/resend", 'POST', expected=201) == {'response_status': 200}

        def history_pair():
            rows = completed(rest(history))
            return rows if {row['response_status'] for row in rows} == {'200', '503'} else None

        accepted, failed = wait_for(history_pair, 'both completed delivery attempts must be recorded')
        assert (accepted['response_status'], failed['response_status']) == ('200', '503')
        expected_fields = {'id', 'url', 'trigger', 'request_headers', 'request_data', 'response_headers',
                           'response_body', 'execution_duration', 'response_status', 'created_at'}
        representation_differences = set()
        for row in (accepted, failed):
            assert set(row) == expected_fields
            assert row['url'] == callback + '/pipeline' and row['trigger'] == 'pipeline_hooks'
            assert row['execution_duration'] >= 0 and datetime.fromisoformat(row['created_at']).tzinfo is not None
            assert row['request_headers']['X-Gitlab-Token'] == '[REDACTED]'
            assert row['request_headers']['X-Gitlab-Event'] == 'Pipeline Hook'
            assert legacy not in json.dumps(row)
            assert row['response_headers']['Content-Type'] == 'text/plain; charset=utf-8'
            assert row['response_body'].startswith('réponse validée\n') and row['response_body'].endswith('…')
            assert len(row['response_body'].encode()) <= 8192
            if not args.base:
                assert '�' in row['response_body'] and '\x00' not in row['response_body']
            matching = [body for headers, body, received in events() if received == int(row['response_status'])
                        and {key.lower(): value for key, value in headers.items()}['idempotency-key'] ==
                        row['request_headers']['Idempotency-Key']]
            wire, = matching
            stored = row['request_data']
            assert wire['object_kind'] == stored['object_kind'] == 'pipeline'
            for field in ('id', 'status', 'ref', 'sha', 'source'):
                assert wire['object_attributes'][field] == stored['object_attributes'][field]
            if args.base:
                representation_differences.update(key for key in wire.keys() | stored.keys()
                                                  if wire.get(key) != stored.get(key))
            else:
                assert wire == stored
        assert accepted['id'] != failed['id'] and accepted['request_data'] == failed['request_data']
        assert accepted['request_headers']['Idempotency-Key'] == failed['request_headers']['Idempotency-Key']

        assert completed(rest(history + '?status=successful')) == [accepted]
        assert completed(rest(history + '?status=500,%20503')) == [failed]
        assert completed(rest(history + '?status%5B%5D=500&status%5B%5D=503')) == [failed]
        assert completed(rest(history + '?status=server_failure')) == [failed]
        assert rest(history + '?status=client_failure') == []
        rows = rest(history)
        assert rest(history + '?per_page=1') == rows[:1]
        assert rest(history + '?per_page=1&page=2') == rows[1:2]
        rest(history + '?status=invalid', expected=400)
        rest(history + '?per_page=21', expected=400)

        isolated = rest('/projects', 'POST', {'name': label + '-other', 'visibility': 'private'}, 201)
        other = f"/projects/{isolated['id']}"
        try:
            rest(other + f"/hooks/{hook['id']}/events", expected=404)
        finally:
            rest(other, 'DELETE', expected=202)
        if not args.base:
            inside, outside = int(accepted['id']), int(failed['id'])
            utc_midnight = "(date_trunc('day', now() AT TIME ZONE 'UTC') - interval '7 days') AT TIME ZONE 'UTC'"
            smoke.run('psql', env['DATABASE_URL'], '-q', '-c',
                      f"UPDATE project_webhook_events SET created_at=({utc_midnight}) "
                      f"+ CASE WHEN id={inside} THEN interval '1 second' ELSE interval '-1 second' END "
                      f"WHERE id IN ({inside},{outside})", env=env)
            assert [int(row['id']) for row in completed(rest(history))] == [inside]
            rest(f'{history}/{outside}/resend', 'POST', expected=404)
            smoke.run('psql', env['DATABASE_URL'], '-q', '-c',
                      f"UPDATE project_webhook_events SET created_at=now()+interval '1 day' WHERE id={inside}",
                      env=env)
            listed = {int(row['id']) for row in rest(history)}
            assert listed.isdisjoint({inside, outside})
            rest(f'{history}/{inside}/resend', 'POST', expected=404)
        rest(hooks + f"/{hook['id']}", 'DELETE', expected=204)
        rest(history, expected=404)
        return {'delivery_mode': 'ce_inline' if args.ce_inline else 'background_worker',
                'failed_delivery_and_manual_resend_have_separate_records': True,
                'event_id_reused_across_deliveries': True, 'status_filters_and_pagination_match': True,
                'response_preview_keeps_utf8_and_respects_8k_limit': True,
                'legacy_token_redacted': True, 'developer_and_other_project_cannot_read_history': True,
                'deleted_hook_history_is_inaccessible': True,
                'reference_wire_and_history_representation_differences': sorted(representation_differences),
                'expired_rows_excluded': True if not args.base else None,
                'future_rows_excluded': True if not args.base else None}
    finally:
        rest(scope, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with owner and peer credentials')
    parser.add_argument('--container', help='Dedicated CE container for the scoped callback allowlist')
    parser.add_argument('--callback-host', default='127.0.0.1')
    parser.add_argument('--ce-inline', action='store_true', help='Use the stock CE sender on a persisted pipeline')
    for name in ('upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    response = RESPONSE if args.base else 'réponse validée\n\x00'.encode() + RESPONSE
    result = run_fixture(args, exercise, response_body=response, retry=True)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
