"""Compare manual project webhook redelivery after a real GitLab Runner job."""
import argparse
from base64 import b64encode
from functools import partial
import json
from pathlib import Path
import secrets
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_pipeline_webhooks import execute_ce_hook, run_fixture
from ci_rules import run_job
from ci_signed_webhooks import signature
from run import api, smoke


def exercise(args, root, env, base, owner, token, callback, _events, schema, *, raw_requests):
    label = 'pipeline-hook-resend-' + uuid4().hex[:8]
    legacy, rotated_legacy = uuid4().hex, uuid4().hex
    original, rotated = (secrets.token_bytes(32) for _ in range(2))
    reference_key = str(uuid4())

    def signing_token(key):
        return 'whsec_' + b64encode(key).decode()

    def rest(path, method='GET', data=None, expected=200, credential=token):
        code, body = api(base, credential, path, method, data)
        assert code == expected, (method, path, code, expected)
        return body

    def resend(path, expected, credential=token):
        request = Request(base + '/api/v4' + path + '/resend', method='POST',
                          headers={'PRIVATE-TOKEN': credential, 'Accept': 'application/json'})
        try:
            response = urlopen(request, timeout=30)
        except HTTPError as error:
            response = error
        with response:
            raw = response.read()
            assert response.code == expected, (response.code, expected, raw)
            return response.headers, json.loads(raw) if response.headers.get_content_type() == 'application/json' else None

    peer = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'resend-peer', env=env).stdout.decode().strip()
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
resend_job:
  tags: ['{label}']
  script: echo webhook-resend-runner
""")
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Webhook QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Check webhook redelivery', cwd=work)
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', cwd=work, credentials=smoke.auth(owner, token))
        wait_for(lambda: api(base, token, scope + '/repository/branches/main')[0] == 200,
                 'webhook fixture branch did not become visible')
        hook = rest(hooks, 'POST', {'url': callback + '/pipeline', 'token': legacy, 'push_events': False,
                    'pipeline_events': True, 'signing_token': signing_token(original)}, 201)
        schema.validate(hook)
        hook_path = hooks + f"/{hook['id']}"
        history = hook_path + '/events'
        second = rest(hooks, 'POST', {'url': callback + '/second', 'push_events': False,
                      'pipeline_events': False}, 201)
        other_history = hooks + f"/{second['id']}/events"

        pipeline = rest(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
        run_job(root, env, base, token, project['id'], 'main', label, args.runner, {'resend_job'},
                trace_marker=b'webhook-resend-runner', pipeline_source='api')
        wait_for(lambda: rest(scope + f"/pipelines/{pipeline['id']}")['status'] == 'success',
                 'webhook fixture pipeline did not succeed')
        if args.ce_inline:
            execute_ce_hook(args.container, callback, hook, pipeline, expected_http=503, event_key=reference_key)

        def completed():
            rows = []
            for row in rest(history):
                attrs = row['request_data']['object_attributes']
                if attrs['id'] != pipeline['id'] or attrs['status'] != 'success':
                    continue
                if not args.ce_inline or row['request_headers']['Idempotency-Key'] == reference_key:
                    rows.append(row)
            return rows

        def recorded():
            rows = completed()
            return rows if any(row['response_status'] == '503' for row in rows) else None

        initial = wait_for(recorded, 'original callback was not recorded')
        saved, = (row for row in initial if row['response_status'] == '503')
        key = saved['request_headers']['Idempotency-Key']
        event = history + f"/{saved['id']}"
        missing = history + f"/{saved['id'] + 10**9}"
        mismatched = other_history + f"/{saved['id']}"

        def captured():
            matches = []
            for received_headers, raw, status in raw_requests.copy():
                headers = {name.lower(): value for name, value in received_headers.items()}
                if headers['idempotency-key'] == key:
                    matches.append((headers, raw, status))
            return matches

        original_delivery, = (match for match in captured() if match[2] == 503)
        before = len(captured())
        time.sleep(3)
        assert before == 1 and len(captured()) == 1 and completed() == initial
        resend(event, 403, peer)
        assert len(captured()) == before

        _, result = resend(event, 201)
        assert result == {'response_status': 200}
        assert len(captured()) == before + 1

        rest(hook_path, 'PUT', {'url': callback + '/moved'})
        _, error = resend(event, 422)
        assert error == {'message': 'The hook URL has changed. This log entry cannot be retried.'}
        assert len(captured()) == before + 1
        rest(hook_path, 'PUT', {'url': callback + '/pipeline', 'token': rotated_legacy,
                              'signing_token': signing_token(rotated)})
        resend(missing, 404)
        resend(mismatched, 404)
        _, result = resend(event, 201)
        assert result == {'response_status': 200}
        headers, error = resend(mismatched, 429)
        assert headers['RateLimit-Name'] == 'web_hook_event_resend'
        assert 0 < int(headers['Retry-After']) <= 60
        assert error == {'message': {
            'error': 'This endpoint has been requested too many times. Try again later.'
        }}, error
        assert len(captured()) == before + 2

        first, second = captured()[-2:]
        for delivery, secret, signing_key in ((first, legacy, original), (second, rotated_legacy, rotated)):
            received, raw, status = delivery
            assert status == 200 and received['x-gitlab-token'] == secret
            assert received['webhook-id'] == received['idempotency-key'] == key
            assert received['webhook-signature'] == signature(signing_key, received, raw)
            assert received['x-gitlab-webhook-uuid'] != original_delivery[0]['x-gitlab-webhook-uuid']
            payload = json.loads(raw)
            for field in ('id', 'ref', 'sha', 'source', 'status'):
                assert payload['object_attributes'][field] == saved['request_data']['object_attributes'][field]
            if not args.base:
                assert raw == original_delivery[1] and payload == saved['request_data']
        assert first[0]['x-gitlab-webhook-uuid'] != second[0]['x-gitlab-webhook-uuid']
        initial_ids = {row['id'] for row in initial}

        def recorded_resends():
            rows = completed()
            return rows if len(rows) >= len(initial_ids) + 2 else None

        rows = wait_for(recorded_resends, 'both manual resends must appear in the history')
        assert initial_ids.issubset(row['id'] for row in rows)
        replayed = [row for row in rows if row['id'] not in initial_ids]
        assert len(replayed) == 2 and all(row['response_status'] == '200' for row in replayed)
        assert all(row['request_headers']['X-Gitlab-Token'] == '[REDACTED]' for row in replayed)
        return {'original_send': 'stock_ce_scoped_sender' if args.ce_inline else 'background_worker',
                'manual_resends_through_live_api': len(replayed),
                'http_503_is_not_automatically_retried': True,
                'saved_pipeline_payload_and_idempotency_key_reused': True,
                'current_legacy_and_signing_credentials_verified': True,
                'developer_denied_and_other_hook_cannot_resend_saved_event': True,
                'changed_destination_denied_without_sending': True,
                'rate_limit_shared_across_hooks_in_project': True,
                'exact_wire_bytes_reused': True if not args.base else None}
    finally:
        rest(scope, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with owner and peer credentials')
    parser.add_argument('--container', help='Dedicated CE container for the scoped callback allowlist')
    parser.add_argument('--callback-host', default='127.0.0.1')
    parser.add_argument('--ce-inline', action='store_true', help='Use the stock CE sender to seed the original event')
    for name in ('upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    raw_requests = []
    result = run_fixture(args, partial(exercise, raw_requests=raw_requests), observe_raw=raw_requests.append, retry=True)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
