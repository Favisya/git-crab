"""Compare a running job token's downstream triggers and Runner variable visibility."""

import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, disposable_server, smoke

MARKER = b'job-trigger-payload-verified'


def post(base, path, body, token=None, method='POST'):
    headers = {'Content-Type': 'application/json'}
    if token:
        headers['PRIVATE-TOKEN'] = token
    request = Request(base + path, method=method, headers=headers,
                      data=json.dumps(body).encode())
    try:
        with urlopen(request, timeout=30) as response:
            raw = response.read()
            return response.status, json.loads(raw) if raw else None
    except HTTPError as error:
        return error.code, None


def exercise(args, root, env, base, target_owner, target_token):
    source_owner = env['QA_PEER_USERNAME'] if args.base else 'job-token-source'
    source_token = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', source_owner, env=env).stdout.decode().strip()
    label = 'job-trigger-' + uuid4().hex[:8]
    target_ref, source_ref = 'trigger-work', 'source-work'
    masked_secret, hidden_secret = uuid4().hex, uuid4().hex

    def call(token, path, method='GET', body=None, expected=200):
        code, result = api(base, token, path, method, body)
        assert code == expected, (method, path, code, expected)
        return result

    def source(path, method='GET', body=None, expected=200):
        return call(source_token, path, method, body, expected)

    def target(path, method='GET', body=None, expected=200):
        return call(target_token, path, method, body, expected)

    def publish(project, branch, config, username, credential):
        checkout = root / branch
        smoke.git(env, 'init', '-b', branch, checkout)
        (checkout / '.gitlab-ci.yml').write_text(config)
        smoke.git(env, 'add', '.', cwd=checkout)
        smoke.git(env, '-c', 'user.name=CI fixture', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Disposable CI job trigger fixture', cwd=checkout)
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + branch, cwd=checkout,
                  credentials=smoke.auth(username, credential))
        path = f"/projects/{project['id']}/repository/branches/{branch}"
        wait_for(lambda: api(base, credential, path)[0] == 200, 'fixture branch was not available')

    def graphql(token, query, project, iid):
        code, data = post(base, '/api/graphql', {
            'query': query, 'variables': {'path': project['path_with_namespace'], 'iid': str(iid)},
        }, token)
        assert code == 200 and not data.get('errors'), (code, data.get('errors'))
        return data['data']['project']['pipeline']

    with ExitStack() as cleanup:
        def create(name, caller):
            project = caller('/projects', 'POST', {
                'name': label + name, 'visibility': 'private', 'auto_devops_enabled': False,
                'initialize_with_readme': True, 'default_branch': 'main',
                'ci_pipeline_variables_minimum_override_role': 'developer',
            }, 201)
            path = f"/projects/{project['id']}"
            cleanup.callback(caller, path, 'DELETE', expected=202)
            return project, path

        origin, origin_path = create('-source', source)
        destination, destination_path = create('-target', target)
        source_user, target_user = source('/user'), target('/user')
        source(origin_path + '/members', 'POST', {'user_id': target_user['id'], 'access_level': 30}, 201)
        target(destination_path + '/members', 'POST', {'user_id': source_user['id'], 'access_level': 30}, 201)
        allowlist = destination_path + '/job_token_scope/allowlist'
        assert target(destination_path + '/job_token_scope')['inbound_enabled'] is True

        variables_path = destination_path + '/variables'
        variable_rows = [
            {'key': 'MASKED_FIXTURE', 'value': masked_secret, 'masked': True, 'raw': True},
            {'key': 'HIDDEN_FIXTURE', 'value': hidden_secret, 'masked_and_hidden': True, 'raw': True},
            {'key': 'FILE_FIXTURE', 'value': 'synthetic file\n', 'variable_type': 'file'},
            {'key': 'PROTECTED_FIXTURE', 'value': 'protected', 'protected': True},
            *({'key': 'SCOPED_FIXTURE', 'value': value, 'environment_scope': scope}
              for scope, value in [('*', 'global'), ('review/*', 'wildcard'), ('review/job', 'exact')]),
        ]
        for item in variable_rows:
            target(variables_path, 'POST', item, 201)
        masked = target(variables_path + '/MASKED_FIXTURE')
        hidden = target(variables_path + '/HIDDEN_FIXTURE')
        assert masked['value'] == masked_secret and masked['masked'] and not masked['hidden']
        assert hidden['value'] is None and hidden['masked'] and hidden['hidden']

        publish(destination, target_ref, f"""spec:
  inputs:
    job:
      default: inspect
---
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "pipeline"'
$[[ inputs.job ]]:
  tags: [{label}-target]
  environment: review/job
  script:
    - test "$CI_PIPELINE_SOURCE" = pipeline
    - test "$FIXTURE" = from-trigger
    - test "$(cat "$FILE_FIXTURE")" = 'synthetic file'
    - test "$SCOPED_FIXTURE" = exact
    - test -z "${{PROTECTED_FIXTURE:-}}"
    - 'printf "visible secret check: %s %s\\n" "$MASKED_FIXTURE" "$HIDDEN_FIXTURE"'
    - echo {MARKER.decode()}
""", target_owner, target_token)
        publish(origin, source_ref, f"""trigger-from-job:
  tags: [{label}-source]
  script: echo source
""", source_owner, source_token)
        runner = source('/user/runners', 'POST', {'runner_type': 'project_type',
            'project_id': origin['id'], 'tag_list': [label + '-source'], 'run_untagged': False}, 201)
        cleanup.callback(source, f"/runners/{runner['id']}", 'DELETE', expected=204)
        manager = 's_' + uuid4().hex[:12]

        def assignment():
            code, response = post(base, '/api/v4/jobs/request', {
                'token': runner['token'], 'system_id': manager,
                'info': {'name':'gitlab-runner','version':'19.6.0','platform':'linux',
                         'architecture':'amd64','executor':'shell'},
            })
            assert code in (201, 204), code
            return response if code == 201 else None

        job = wait_for(assignment, 'coordinator did not assign the source job')
        origin_pipeline = source(origin_path + '/pipelines?ref=' + source_ref)[0]
        trigger_path = '/api/v4' + destination_path + '/trigger/pipeline'

        def invoke(expected, name='inspect'):
            code, payload = post(base, trigger_path, {
                'token': job['token'], 'ref': target_ref,
                'variables': {'FIXTURE': 'from-trigger'}, 'inputs': {'job': name},
            })
            allowed = (expected,) if isinstance(expected, int) else expected
            assert code in allowed, (code, allowed)
            return payload

        invoke(404)
        target(allowlist, 'POST', {'target_project_id': origin['id']}, 201)
        member = destination_path + f"/members/{source_user['id']}"
        target(member, 'PUT', {'access_level': 20})
        invoke(400)
        target(member, 'PUT', {'access_level': 30})
        pipelines = [invoke(201), invoke(201, 'repeat')]
        assert pipelines[0]['id'] != pipelines[1]['id']
        for pipeline in pipelines:
            assert pipeline['source'] == 'pipeline'
            values = {row['key']: row for row in target(destination_path + f"/pipelines/{pipeline['id']}/variables")}
            payload = values['TRIGGER_PAYLOAD']
            assert values['FIXTURE']['value'] == 'from-trigger' and payload['variable_type'] == 'file'
            assert 'token' not in json.loads(payload['value']) and job['token'] not in payload['value']
            graph = graphql(target_token, '''query($path:ID!,$iid:ID!){project(fullPath:$path){pipeline(iid:$iid){
                upstream{iid project{fullPath}} sourceJob{name}
            }}}''', destination, pipeline['iid'])
            assert graph['upstream']['iid'] == str(origin_pipeline['iid'])
            assert graph['upstream']['project']['fullPath'] == origin['path_with_namespace']
            assert graph['sourceJob']['name'] == 'trigger-from-job'
        graph = graphql(source_token, '''query($path:ID!,$iid:ID!){project(fullPath:$path){pipeline(iid:$iid){
            downstream {nodes{iid project{fullPath}}}
        }}}''', origin, origin_pipeline['iid'])
        assert {(row['iid'], row['project']['fullPath']) for row in graph['downstream']['nodes']} == {
            (str(pipeline['iid']), destination['path_with_namespace']) for pipeline in pipelines
        }

        run_job(root, env, base, target_token, destination['id'], target_ref, label + '-target', args.runner,
                {'inspect', 'repeat'}, trace_marker=MARKER, pipeline_source='pipeline', settle_timeout=15)
        for pipeline in pipelines:
            jobs = target(destination_path + f"/pipelines/{pipeline['id']}/jobs")
            code, trace = smoke.api(base, '/api/v4' + destination_path + f"/jobs/{jobs[0]['id']}/trace",
                                    'Bearer ' + target_token)
            assert code == 200 and b'visible secret check: [MASKED] [MASKED]' in trace
            assert masked_secret.encode() not in trace and hidden_secret.encode() not in trace

        protected = destination_path + '/protected_branches'
        target(protected, 'POST', {'name': target_ref, 'push_access_level': 40,
                                   'merge_access_level': 40}, 201)
        invoke(400)
        target(protected + '/' + target_ref, 'DELETE', expected=204)
        target(destination_path, 'PUT', {'builds_access_level': 'disabled'})
        invoke(400)
        target(destination_path, 'PUT', {'builds_access_level': 'enabled'})
        target(allowlist + f"/{origin['id']}", 'DELETE', expected=204)
        invoke(404)
        target(allowlist, 'POST', {'target_project_id': origin['id']}, 201)
        target(member, 'DELETE', expected=204)
        invoke(404)
        target(destination_path + '/members', 'POST', {'user_id': source_user['id'], 'access_level': 30}, 201)
        finished, _ = post(base, f"/api/v4/jobs/{job['id']}", {'token': job['token'], 'state': 'success'},
                           method='PUT')
        assert finished == 200, finished
        wait_for(lambda: source(origin_path + f"/jobs/{job['id']}")['status']=='success',
                 'source job did not finish')
        # CE can report a completed job as unauthorized or its retired credential as missing.
        invoke((401, 404))

        return {'authorized_targets': len(pipelines), 'scoped_or_revoked_token_statuses': [404, 400, 400, 400, 404, 404],
                'completed_job_credential_rejected': True,
                'upstream_and_source_job_visible': True, 'trigger_payload_has_no_token': True,
                'runner_environment_scope_file_protection_and_masking': True,
                'hidden_value_redacted_in_rest': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable pinned CE with owner and peer credentials')
    parser.add_argument('--runner', required=True, type=Path)
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    with disposable_server(args.base, prefix='ci-job-token-trigger-') as (root, env, base, owner, token):
        if args.base:
            status, version = api(base, token, '/version')
            assert status == 200 and version['version'] == '19.6.2' and PIN.startswith(version['revision'])
        result = json.dumps(exercise(args, root, env, base, owner, token), indent=2) + '\n'
        if args.output:
            args.output.write_text(result)
        print(result, end='')
