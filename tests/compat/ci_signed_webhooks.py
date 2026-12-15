"""Verify GitLab webhook signatures against exact HTTP bytes from real Runner pipelines."""
import argparse
from base64 import b64encode
from functools import partial
import hmac
import json
from pathlib import Path
import secrets
from uuid import uuid4

from ci_deployments import wait_for
from ci_pipeline_webhooks import execute_ce_hook, run_fixture
from ci_rules import run_job
from run import api, smoke


def signature(key, headers, body):
    message = f"{headers['webhook-id']}.{headers['webhook-timestamp']}.".encode() + body
    return 'v1,' + b64encode(hmac.digest(key, message, 'sha256')).decode()


def exercise(args, root, env, base, owner, token, callback, _events, schema, *, raw_requests):
    label = 'pipeline-hook-signed-' + uuid4().hex[:8]
    legacy = uuid4().hex
    original, rotated = (secrets.token_bytes(32) for _ in range(2))

    def signing_token(key):
        return 'whsec_' + b64encode(key).decode()

    def rest(path, method='GET', body=None, expected=200):
        code, response = api(base, token, path, method, body)
        assert code == expected, (method, path, code, expected)
        return response

    project = rest('/projects', 'POST', {'name': label, 'visibility': 'private', 'auto_devops_enabled': False}, 201)
    scope = f"/projects/{project['id']}"
    hooks = scope + '/hooks'
    work = root / 'repo'

    def check_config(row, signed, has_legacy):
        schema.validate(row)
        assert row['signing_token_present'] is signed and row['token_present'] is has_legacy
        assert 'signing_token' not in row and 'token' not in row
        serialized = json.dumps(row)
        assert all(secret not in serialized for secret in (legacy, signing_token(original), signing_token(rotated)))

    try:
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(f"""workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
signed_job:
  tags: ['{label}']
  script: echo signed-webhook-runner
""")
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=Webhook QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Check signed webhooks', cwd=work)
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', cwd=work, credentials=smoke.auth(owner, token))
        wait_for(lambda: api(base, token, scope + '/repository/branches/main')[0] == 200,
                 'webhook fixture branch did not become visible')

        creation = {'url': callback + '/initial', 'pipeline_events': True,
                    'push_events': False, 'token': legacy}
        for invalid in ('', 'wrong-prefix', signing_token(original)[:-1], 'whsec_' + 'A' * 42 + 'B='):
            rest(hooks, 'POST', creation | {'signing_token': invalid}, 422)
        assert rest(hooks) == []
        initial = rest(hooks, 'POST', creation | {'signing_token': signing_token(original)}, 201)
        hook_path = hooks + f"/{initial['id']}"
        check_config(initial, True, True)
        moved = rest(hook_path, 'PUT', {'url': callback + '/pipeline'})
        check_config(moved, True, False)
        restored = rest(hook_path, 'PUT', {'token': legacy})
        check_config(restored, True, True)
        check_config(rest(hook_path), True, True)
        listed, = rest(hooks)
        check_config(listed, True, True)

        def deliver(hook, key, wrong_key=None):
            pipeline = rest(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
            run_job(root, env, base, token, project['id'], 'main', label, args.runner, {'signed_job'},
                    trace_marker=b'signed-webhook-runner', pipeline_source='api')
            wait_for(lambda: rest(scope + f"/pipelines/{pipeline['id']}")['status'] == 'success',
                     'signed pipeline did not succeed')
            if args.ce_inline:
                execute_ce_hook(args.container, callback, hook, pipeline)

            def deliveries():
                rows = []
                for headers, raw, status in raw_requests:
                    attrs = json.loads(raw)['object_attributes']
                    if attrs['id'] == pipeline['id'] and attrs['status'] == 'success':
                        rows.append(({name.lower(): value for name, value in headers.items()}, raw, status))
                return rows

            wait_for(lambda: any(status == 200 for _, _, status in deliveries()), 'signed callback did not arrive')
            captured = deliveries()
            for headers, raw, _ in captured:
                assert headers['x-gitlab-event'] == 'Pipeline Hook'
                assert headers['webhook-id'] == headers['idempotency-key'] and headers['x-gitlab-token'] == legacy
                assert headers['webhook-timestamp'].isdigit()
                if key is None:
                    assert 'webhook-signature' not in headers
                else:
                    received = headers['webhook-signature']
                    assert hmac.compare_digest(received, signature(key, headers, raw))
                    assert not hmac.compare_digest(received, signature(key, headers, raw + b' '))
                    if wrong_key:
                        assert not hmac.compare_digest(received, signature(wrong_key, headers, raw))
        deliver(restored, original, rotated)
        replacement = rest(hook_path, 'PUT', {'signing_token': signing_token(rotated)})
        check_config(replacement, True, True)
        deliver(replacement, rotated, original)
        unsigned = rest(hook_path, 'PUT', {'signing_token': None})
        check_config(unsigned, False, True)
        deliver(unsigned, None)
        return {'delivery_mode': 'ce_inline' if args.ce_inline else 'background_worker',
                'malformed_signing_tokens_rejected': True, 'legacy_and_signing_headers_can_coexist': True,
                'raw_body_hmac_matches': True, 'modified_body_and_old_key_do_not_verify': True,
                'only_presence_returned_by_rest': True, 'url_move_preserves_signing_only': True,
                'signing_key_rotation_and_removal': True}
    finally:
        rest(scope, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with an owner credential')
    parser.add_argument('--container', help='Dedicated CE container for the scoped callback allowlist')
    parser.add_argument('--callback-host', default='127.0.0.1')
    parser.add_argument('--ce-inline', action='store_true', help='Use the stock CE sender on a persisted pipeline')
    for name in ('upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    raw_requests = []
    report = run_fixture(args, partial(exercise, raw_requests=raw_requests), observe_raw=raw_requests.append)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
