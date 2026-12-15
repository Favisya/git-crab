"""Compare ordinary and confidential project issue webhooks on CE and Forge."""
import argparse
from functools import partial
import json
from pathlib import Path
from uuid import UUID, uuid4

from ci_deployments import wait_for
from ci_pipeline_webhooks import run_fixture
from run import api, smoke


def exercise(args, root, env, base, owner, token, callback, events, schema, *, private_only=None):
    name = 'issue-hooks-' + uuid4().hex[:8]
    secrets = {kind: uuid4().hex for kind in ('issue', 'confidential_issue')}

    def rest(path, method='GET', body=None, expected=200, credential=token):
        code, result = api(base, credential, path, method, body)
        assert code == expected, (method, path, code, expected)
        return result

    project = rest('/projects', 'POST', {'name': name, 'visibility': 'private'}, 201)
    prefix = f"/projects/{project['id']}"
    hooks = prefix + '/hooks'
    issues = prefix + '/issues'
    actor = rest('/user')['id']
    peer_token = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'issue-hook-peer', env=env).stdout.decode().strip()
    peer = rest('/user', credential=peer_token)['id']
    history = {}
    history_seeds = 0

    def belongs(data, iid):
        return data['project']['id'] == project['id'] and data['object_attributes']['iid'] == iid

    def delivered(iid, action, occurrence=1):
        selected = [(headers, data) for headers, data, status in events()
                    if belongs(data, iid) and data['object_attributes']['action'] == action and status == 200]
        return selected[occurrence - 1] if len(selected) >= occurrence else None

    def issue_history(kind, iid):
        return [row for row in rest(history[kind]) if belongs(row['request_data'], iid)]

    def event(issue, action, kind, event_actor, occurrence=1):
        nonlocal history_seeds
        iid = issue['iid']
        if args.ce_history and occurrence == 1:
            def original():
                return next((row for row in issue_history(kind, iid)
                             if row['request_data']['object_attributes']['action'] == action), None)

            row = wait_for(original, f'original CE worker did not log {action}', timeout=45)
            assert row['trigger'] == kind + '_hooks'
            if row['response_status'] == 'internal error':
                replay = rest(history[kind] + f"/{row['id']}/resend", 'POST', expected=201)
                assert replay == {'response_status': 200}
                history_seeds += 1
        headers, data = wait_for(lambda: delivered(iid, action, occurrence),
                                 f'{action} callback for issue {iid} did not arrive', timeout=45)
        headers = {key.lower(): value for key, value in headers.items()}
        assert headers['x-gitlab-token'] == secrets[kind]
        assert headers['x-gitlab-event'] == ('Issue Hook' if kind == 'issue' else 'Confidential Issue Hook')
        assert str(UUID(headers['idempotency-key'])) == headers['webhook-id']
        assert data['object_kind'] == 'issue' and data['event_type'] == kind
        assert data['user']['id'] == event_actor and data['user']['email'] == '[REDACTED]'
        assert data['project']['id'] == project['id']
        assert data['project']['path_with_namespace'] == project['path_with_namespace']
        assert data['project']['visibility_level'] == 0
        attrs = data['object_attributes']
        assert attrs['id'] == issue['id'] and attrs['project_id'] == project['id']
        assert attrs['author_id'] == actor and attrs['type'] == 'Issue'
        assert attrs['url'] == issue['web_url']
        for key in ('title', 'description', 'confidential', 'state'):
            assert attrs[key] == issue[key], (key, attrs[key], issue[key])
        assert attrs['state_id'] == (2 if issue['state'] == 'closed' else 1)
        return data

    try:
        rest(prefix + '/members', 'POST', {'user_id': peer, 'access_level': 30}, 201)
        labels = rest(prefix + '/labels', 'POST', {'name': 'follow-up', 'color': '#446688'}, 201)
        for kind, flag, path in [
            ('issue', 'issues_events', '/issue'),
            ('confidential_issue', 'confidential_issues_events', '/confidential-issue'),
        ]:
            fields = {'url': callback + path, 'token': secrets[kind], 'push_events': False, flag: True}
            rest(hooks, 'POST', fields, 403, peer_token)
            hook = rest(hooks, 'POST', fields, 201)
            schema.validate(hook)
            assert hook[flag] is True
            other = 'issues_events' if flag == 'confidential_issues_events' else 'confidential_issues_events'
            assert hook[other] is False
            history[kind] = f"{hooks}/{hook['id']}/events"

        for kind in ('issue', 'confidential_issue'):
            confidential = kind == 'confidential_issue'
            if private_only is not None and confidential != private_only:
                continue
            initial = {'title': kind + ' initial', 'description': 'Initial content', 'confidential': confidential}
            issue = rest(issues, 'POST', initial, 201)
            endpoint = issues + f"/{issue['iid']}"
            opened = event(issue, 'open', kind, actor)
            assert opened['changes']['title'] == {'previous': None, 'current': initial['title']}
            if confidential:
                assert opened['changes']['confidential'] == {'previous': False, 'current': True}
            changes = {'title': kind + ' edited', 'description': 'Edited content', 'assignee_ids': [peer],
                       'labels': 'follow-up', 'due_date': '2026-12-15'}
            edited = rest(endpoint, 'PUT', changes, credential=peer_token)
            updated = event(edited, 'update', kind, peer)
            for field in ('title', 'description'):
                assert updated['changes'][field] == {'previous': initial[field], 'current': changes[field]}
            assert updated['object_attributes']['assignee_ids'] == [peer]
            assert updated['object_attributes']['due_date'] == '2026-12-15'
            assert updated['assignees'][0]['id'] == peer
            assert [label['id'] for label in updated['labels']] == [labels['id']]
            assert updated['object_attributes']['labels'] == updated['labels']
            assert updated['changes']['labels']['previous'] == []
            assert updated['changes']['labels']['current'] == updated['labels']
            closed = rest(endpoint, 'PUT', {'state_event': 'close'}, credential=peer_token)
            event(closed, 'close', kind, peer)
            reopened = rest(endpoint, 'PUT', {'state_event': 'reopen'}, credential=peer_token)
            event(reopened, 'reopen', kind, peer)

            def recorded():
                rows = [row for row in issue_history(kind, issue['iid']) if row['response_status'] == '200']
                actions = {row['request_data']['object_attributes']['action'] for row in rows}
                return rows if actions >= {'open', 'update', 'close', 'reopen'} else None

            rows = wait_for(recorded, f'{kind} history did not capture the lifecycle')
            assert all(row['request_headers']['X-Gitlab-Token'] == '[REDACTED]' for row in rows)
            assert all(row['trigger'] == kind + '_hooks' and row['response_status'] == '200' for row in rows)
            row = next(row for row in rows if row['request_data']['object_attributes']['action'] == 'open')
            replay = rest(history[kind] + f"/{row['id']}/resend", 'POST', expected=201)
            assert replay == {'response_status': 200}
            event(issue, 'open', kind, actor, occurrence=2)

        if not args.base:
            unpublished = rest(issues, 'POST', {'title': 'Unpublished title',
                               'description': 'Unpublished text', 'confidential': True}, 201)
            event(unpublished, 'open', 'confidential_issue', actor)
            published = rest(issues + f"/{unpublished['iid']}", 'PUT', {'title': 'Published title',
                             'description': 'Published text', 'confidential': False})
            updated = event(published, 'update', 'issue', actor)
            assert updated['changes'] == {'confidential': {'previous': True, 'current': False}}
            assert 'Unpublished' not in json.dumps(updated)

        observed = events()
        for headers, body, _ in observed:
            if body['project']['id'] != project['id']:
                continue
            kind = body['event_type']
            assert headers['X-Gitlab-Token'] == secrets[kind]
            assert body['object_attributes']['confidential'] is (kind == 'confidential_issue')
        for kind, path in history.items():
            flag = 'issues_events' if kind == 'issue' else 'confidential_issues_events'
            rest(path.removesuffix('/events'), 'PUT', {flag: False})
        disabled = rest(issues, 'POST', {'title': 'Disabled hooks'}, 201)
        assert all(not any(row['request_data']['object_attributes']['iid'] == disabled['iid']
                           for row in rest(path)) for path in history.values())
        assert all(not belongs(body, disabled['iid']) for _, body, _ in events())
        return {'delivery': 'ce_history_and_live_resend' if args.ce_history else 'ordinary_background_worker',
                'history_rows_resent_after_receiver_policy_denied_original_attempt': history_seeds,
                'open_update_close_reopen': True,
                'maintainer_hook_configuration_and_developer_issue_updates': True,
                'issue_ids_actor_description_title_labels_assignee_due_date_and_changes': True,
                'privacy_flags_and_destinations_are_independent': True,
                'prior_confidential_revision_omitted_when_publishing': True if not args.base else None,
                'manual_resend_and_secret_redaction': True,
                'disabled_hooks_do_not_receive_new_issues': True}
    finally:
        rest(prefix, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with owner and peer credentials')
    parser.add_argument('--container', help='Dedicated CE container for the scoped callback allowlist')
    parser.add_argument('--callback-host', default='127.0.0.1')
    parser.add_argument('--ce-inline', action='store_true', help='Relay callbacks via the CE container loopback')
    parser.add_argument('--ce-history', action='store_true',
                        help='Use live resend of stock worker history to verify callbacks if the worker policy blocks delivery')
    for name in ('upstream', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    assert not args.ce_history or args.base, 'history fallback is only for the stock CE fixture'
    fixture = partial(run_fixture, args, retry=False, paths=('/issue', '/confidential-issue'))
    if args.ce_history:
        # The stock API allows five manual resends per user and project per minute.
        result = {name: fixture(partial(exercise, private_only=confidential)) for name, confidential
                  in [('ordinary', False), ('confidential', True)]}
    else:
        result = fixture(exercise)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
