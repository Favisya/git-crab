"""Compare project trigger credentials and a real input-driven pipeline with CE."""
import argparse
import json
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import quote, urlencode
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke


def exercise(args, root, env, base, owner, token):
    suffix = uuid4().hex[:8]
    label = 'trigger-qa-' + suffix
    peer = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'pipeline-trigger-peer', env=env).stdout.decode().strip()
    marker = b'trigger-runner-verified'

    def rest(path, method='GET', data=None, status=200, credential=token):
        observed, result = api(base, credential, path, method, data)
        assert observed == status, (method, path, observed, status)
        return result

    def trigger(project, secret, body, status=201, headers=None, encoding='json', ref=None):
        fields = {'token': secret, **body}
        if encoding == 'form':
            type_, data = 'application/x-www-form-urlencoded', urlencode(fields)
        elif encoding == 'multipart':
            boundary = uuid4().hex
            type_ = 'multipart/form-data; boundary=' + boundary
            data = ''.join(f'--{boundary}\r\nContent-Disposition: form-data; name="{key}"\r\n\r\n{value}\r\n'
                           for key, value in fields.items()) + f'--{boundary}--\r\n'
        else:
            type_, data = 'application/json', json.dumps(fields)
        route = project + ('/ref/' + quote(ref, safe='') if ref else '') + '/trigger/pipeline'
        request = Request(base + '/api/v4' + route, method='POST',
                          headers={'Content-Type': type_, **(headers or {})}, data=data.encode())
        try:
            with urlopen(request, timeout=30) as response:
                assert response.status == status, (response.status, status)
                return json.load(response)
        except HTTPError as error:
            assert error.code == status, (error.code, status)
            return None

    def create_project(name):
        return rest('/projects', 'POST', {'name': name, 'visibility': 'private', 'default_branch': 'main',
                    'auto_devops_enabled': False}, 201)

    entry = create_project(label)
    project = f"/projects/{entry['id']}"
    other_project = None
    try:
        other = create_project('unrelated-' + suffix)
        other_project = f"/projects/{other['id']}"
        work = root / 'repo'
        smoke.git(env, 'init', '-b', 'main', work)
        job = {
            'workflow': {'rules': [{'if': '$CI_PIPELINE_SOURCE == "trigger" && $CI_PIPELINE_TRIGGERED == "true"'}]},
            '$[[ inputs.job ]]': {'tags': [label], 'script': [
                'test "$CI_PIPELINE_SOURCE" = trigger',
                'test "$CI_PIPELINE_TRIGGERED" = true',
                'test "$QA_TRIGGER_VALUE" = selected',
                f'test "$GITLAB_USER_LOGIN" = "{owner}"',
                '''python3 -c 'import json, os; doc=json.load(open(os.environ["TRIGGER_PAYLOAD"])); assert "token" not in doc and doc["variables"]["QA_TRIGGER_VALUE"]=="selected" and doc["inputs"]["job"]=="from_trigger"' ''',
                f'echo {marker.decode()}',
            ]},
        }
        (work / '.gitlab-ci.yml').write_text(
            'spec:\n  inputs:\n    job:\n      default: scheduled\n---\n' + json.dumps(job))
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Pipeline Trigger QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Register a project trigger fixture [ci skip]', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        remote = base + '/' + entry['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', 'HEAD:refs/heads/' + label,
                  cwd=work, credentials=smoke.auth(owner, token))
        wait_for(lambda: api(base, token, project + '/repository/branches/' + label)[0] == 200, 'trigger branch not visible')
        triggers = project + '/triggers'
        created = rest(triggers, 'POST', {'description': 'Original description'}, 201)
        secret = created['token']
        assert len(secret) > 16 and created['owner']['username'] == owner and created['last_used'] is None
        path = triggers + f"/{created['id']}"
        assert rest(path)['token'] == secret and rest(triggers)[0]['token'] == secret
        edited = rest(path, 'PUT', {'description': 'Updated description'})
        assert edited['token'] == secret and edited['description'] == 'Updated description'
        peer_id = rest('/user', credential=peer)['id']
        rest(triggers, status=404, credential=peer)
        rest(project + '/members', 'POST', {'user_id': peer_id, 'access_level': 40}, 201)
        peer_view = rest(path, credential=peer)
        assert peer_view['token'] == secret.removeprefix('glptt-')[:4]
        assert rest(triggers, credential=peer)[0]['token'] == peer_view['token']
        rest(path, 'PUT', {'description': 'Unauthorized edit'}, 403, credential=peer)
        assert rest(path)['description'] == 'Updated description'
        peer_trigger = rest(triggers, 'POST', {'description': 'Membership revocation fixture'}, 201, credential=peer)
        rest(project + f'/members/{peer_id}', 'PUT', {'access_level': 20})
        trigger(project, peer_trigger['token'], {'ref': label}, status=400)
        rest(project + f'/members/{peer_id}', 'DELETE', status=204)
        trigger(project, peer_trigger['token'], {'ref': label}, status=404)
        trigger(other_project, secret, {'ref': label}, status=404)
        trigger(project, 'glptt-invalid-credential', {'ref': label}, status=404)
        trigger(project, secret, {'ref': label}, status=403, headers={'X-Gitlab-Event': 'Pipeline Hook'})
        assert rest(path)['last_used'] is None

        payload = {'ref': label, 'variables[QA_TRIGGER_VALUE]': 'selected', 'inputs[job]': 'from_trigger'}
        pipeline = trigger(project, secret, payload, encoding='form')
        assert pipeline['source'] == 'trigger' and pipeline['sha'] == sha and pipeline['ref'] == label
        assert rest(path)['last_used'] is not None
        if not args.base:
            encrypted = smoke.run('psql', '-XqAt', env['DATABASE_URL'], '-c',
                                  'SELECT octet_length(encrypted_token)>32 AND octet_length(token_digest)=32 '
                                  f'FROM ci_pipeline_triggers WHERE id={int(created["id"])}', env=env).stdout.strip()
            assert encrypted == b't'
        run_job(root, env, base, token, entry['id'], label, label, args.runner, {'from_trigger'},
                trace_marker=marker, pipeline_source='trigger')
        fields = {key: value for key, value in payload.items() if key != 'ref'}
        via_multipart = trigger(project, secret, fields, encoding='multipart', ref=label)
        assert via_multipart['source'] == 'trigger' and via_multipart['sha'] == sha and via_multipart['id'] != pipeline['id']
        run_job(root, env, base, token, entry['id'], label, label, args.runner, {'from_trigger'},
                trace_marker=marker, pipeline_source='trigger')
        rest(path, 'DELETE', status=204)
        trigger(project, secret, {'ref': label}, status=404)
        assert rest(project + f"/pipelines/{pipeline['id']}")['status'] == 'success'
        assert rest(project + f"/pipelines/{via_multipart['id']}")['status'] == 'success'
        return {
            'creator_manages_trigger_and_only_creator_reads_full_secret': True,
            'nonmember_wrong_project_revocation_and_pipeline_hook_rejected': True,
            'downgraded_trigger_owner_cannot_start_a_pipeline': True,
            'official_runner_reads_trigger_source_variable_input_and_redacted_payload': True,
            'urlencoded_and_multipart_ref_route_both_run': True,
            'deleting_token_preserves_pipeline': True,
            'forge_checks_encrypted_secret_and_fixed_digest_storage': True if not args.base else None,
        }
    finally:
        if other_project:
            rest(other_project, 'DELETE', status=202)
        rest(project, 'DELETE', status=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with owner and peer credentials')
    for name in ('upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='pipeline-trigger-') as (root, env, base, owner, token):
        report = exercise(args, root, env, base, owner, token)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
