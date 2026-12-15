"""Run job-backed deployments against Forge and the pinned CE release."""
import argparse
import json
from pathlib import Path
import subprocess
import time
from urllib.parse import urlencode
from uuid import uuid4

from ci_rules import run_job
from run import HERE, PIN, api, git, disposable_server, smoke

SCHEMAS = 'spec/fixtures/api/schemas'


def wait_for(read, description, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if result := read():
            return result
        time.sleep(.3)
    raise AssertionError(description)


def exercise(root, env, base, username, token, args):
    label = 'deploy-qa-' + uuid4().hex[:8]
    name = 'review/' + label
    marker = b'deployment-runner-verified'
    project_url = 'https://example.invalid/deployed'
    contracts = []

    def call(path, method='GET', data=None, expected=200, schema=None):
        status, body = api(base, token, path, method, data)
        assert status == expected, (method, path, status, expected)
        if schema:
            contracts.append({'route': path, 'schema': 'public_api/v4/' + schema + '.json',
                              'http': status, 'body': body})
            if expected != 200:
                contracts[-1]['expected_http'] = expected
        return body

    project = call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                        'auto_devops_enabled': False}, 201)
    project_id = project['id']
    scope = f'/projects/{project_id}'
    deploys = scope + '/deployments'
    environments = scope + '/environments'
    work = root / 'repo'
    smoke.git(env, 'init', '-b', label, work)
    (work / '.gitlab-ci.yml').write_text(f'''
default:
  tags: [{label}]
stages: [setup, deploy, verify, cleanup]
prepare:
  stage: setup
  environment:
    name: review/$CI_COMMIT_REF_SLUG
    action: prepare
  script:
    - test "$CI_ENVIRONMENT_NAME" = "{name}"
    - test "$CI_ENVIRONMENT_ACTION" = prepare
    - test "$CI_ENVIRONMENT_TIER" = development
    - test -n "$CI_ENVIRONMENT_ID"
    - test -n "$CI_ENVIRONMENT_SLUG"
    - echo "$CI_ENVIRONMENT_ID/$CI_ENVIRONMENT_SLUG {marker.decode()}"
deploy:
  stage: deploy
  environment:
    name: review/$CI_COMMIT_REF_SLUG
    deployment_tier: staging
    url: {project_url}
  script:
    - test "$CI_ENVIRONMENT_ACTION" = start
    - test "$CI_ENVIRONMENT_TIER" = staging
    - test "$CI_ENVIRONMENT_URL" = "{project_url}"
    - echo "$CI_ENVIRONMENT_ID/$CI_ENVIRONMENT_SLUG {marker.decode()}"
failure:
  stage: verify
  allow_failure: true
  environment:
    name: review/$CI_COMMIT_REF_SLUG
    deployment_tier: production
    url: https://example.invalid/failed
  script: exit 1
stop:
  stage: cleanup
  when: manual
  environment:
    name: review/$CI_COMMIT_REF_SLUG
    action: stop
  script:
    - test "$CI_ENVIRONMENT_URL" = "{project_url}"
    - test "$CI_ENVIRONMENT_TIER" = staging
    - test "$CI_ENVIRONMENT_ACTION" = stop
    - echo "$CI_ENVIRONMENT_ID/$CI_ENVIRONMENT_SLUG {marker.decode()}"
''')
    smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
    smoke.git(env, '-c', 'user.name=Deployment QA', '-c', 'user.email=qa@example.invalid',
              'commit', '-m', 'Exercise deploy and stop jobs', cwd=work)
    sha = smoke.git(env, 'rev-parse', 'HEAD', cwd=work).stdout.decode().strip()
    remote = base + '/' + project['path_with_namespace'] + '.git'

    def jobs():
        pipelines = call(scope + '/pipelines?' + urlencode({'ref': label, 'source': 'push'}))
        if not pipelines:
            return {}
        rows = call(scope + f"/pipelines/{pipelines[0]['id']}/jobs")
        return {entry['name']: entry for entry in rows}

    def environment():
        rows = call(environments + '?' + urlencode({'name': name}))
        return rows[0] if rows else None

    def history(**query):
        return call(deploys + '?' + urlencode(query))

    try:
        assert history() == []
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + label, cwd=work,
                  credentials=smoke.auth(username, token))
        before = wait_for(environment, 'the environment must exist before Runner claims a job')
        environment_id = before['id']
        env_path = environments + f'/{environment_id}'
        assert before['tier'] == 'development' and before['external_url'] is None, before
        assert before['state'] == 'available'
        assert call(env_path)['last_deployment'] is None
        assert history() == []

        assert run_job(root, env, base, token, project_id, label, label, args.runner,
                       {'prepare', 'deploy'}, trace_marker=marker)
        attempts = jobs()
        assert attempts['prepare']['status'] == attempts['deploy']['status'] == 'success'
        for job in ('prepare', 'deploy'):
            status, trace = smoke.api(base, '/api/v4' + scope + f"/jobs/{attempts[job]['id']}/trace",
                                      'Bearer ' + token)
            assert status == 200 and f"{environment_id}/{before['slug']}".encode() in trace

        def deployed():
            result = call(env_path)
            return result if result['external_url'] == project_url else None

        successful = wait_for(deployed, 'successful deployment must publish the configured URL')
        assert successful['state'] == 'available' and successful['tier'] == 'staging'
        deployment, = history(environment=name, status='success')
        assert deployment['environment']['id'] == environment_id
        assert deployment['iid'] == 1 and deployment['ref'] == label and deployment['sha'] == sha
        assert deployment['deployable']['id'] == attempts['deploy']['id']
        assert deployment['user']['username'] == username
        assert successful['last_deployment']['id'] == deployment['id']
        assert 'environment' not in successful['last_deployment']
        call(env_path, schema='environment')
        deploy_path = deploys + f"/{deployment['id']}"
        assert call(deploy_path, schema='deployment') == deployment
        call(scope + f"/deployments/{deployment['id'] + 999999}", expected=404)
        call(deploys + '?status=unknown', expected=400)
        call(deploys + '?updated_after=2000-01-01T00:00:00Z', expected=400)
        assert history(status='success', order_by='finished_at',
                       finished_after='2000-01-01T00:00:00Z') == [deployment]

        assert run_job(root, env, base, token, project_id, label, label, args.runner,
                       {'failure'}, trace_marker=None, expected_status='failed')
        failed = wait_for(lambda: history(status='failed'), 'failed deployment must be visible')
        failure, = failed
        assert failure['iid'] == 2
        assert failure['deployable']['id'] == jobs()['failure']['id']
        assert history(environment='absent') == []
        assert [row['iid'] for row in history(order_by='iid', sort='desc', per_page=1)] == [2]
        assert [row['iid'] for row in history(order_by='iid', sort='desc', per_page=1, page=2)] == [1]
        assert call(env_path)['last_deployment']['id'] == deployment['id']
        assert call(env_path)['external_url'] == project_url
        failure_path = f"{deploys}/{failure['id']}"
        failed_deployment = call(failure_path, schema='deployment')
        assert failed_deployment['status'] == 'failed'
        assert failed_deployment['deployable']['failure_reason'] == 'script_failure'

        retry = call(scope + f"/jobs/{jobs()['failure']['id']}/retry", 'POST', expected=201)
        pending = wait_for(lambda: history(status='created'), 'retry must get a new deployment')
        retried, = pending
        assert retried['iid'] == 3 and retried['deployable']['id'] == retry['id']
        call(scope + f"/jobs/{retry['id']}/cancel", 'POST', expected=201)
        wait_for(lambda: history(status='canceled'), 'deployment cancellation must follow the job')
        stop = jobs()['stop']
        assert stop['status'] == 'manual'
        call(scope + f"/jobs/{stop['id']}/play", 'POST')
        run_job(root, env, base, token, project_id, label, label, args.runner, trace_marker=marker)

        def stopped():
            result = call(env_path)
            return result if result['state'] == 'stopped' else None

        assert wait_for(stopped, 'successful stop job must stop the environment')
        assert jobs()['stop']['status'] == 'success'
        assert len(history()) == 3
        redeploy = call(scope + f"/jobs/{attempts['deploy']['id']}/retry", 'POST', expected=201)
        run_job(root, env, base, token, project_id, label, label, args.runner, trace_marker=marker)

        def restarted():
            result = call(env_path)
            return result if result['state'] == 'available' and result['last_deployment']['deployable']['id'] == redeploy['id'] else None

        assert wait_for(restarted, 'successful retry must reopen the stopped environment')
        call(deploy_path, 'PUT', {'status': 'failed'}, 403)
        call(deploy_path, 'DELETE', expected=204)
        call(deploy_path, expected=404)
        assert deployment['id'] not in {row['id'] for row in history()}

        external_name = 'review/external'
        external_data = {'environment': external_name, 'sha': sha, 'ref': label, 'tag': False}
        call(deploys, 'POST', external_data | {'sha': '0' * 40, 'status': 'running'}, 400)
        external = call(deploys, 'POST', external_data | {'status': 'running'}, 201, 'deployment')
        assert external['deployable'] is None and external['user']['username'] == username
        external_path = deploys + f"/{external['id']}"
        external_env = environments + f"/{external['environment']['id']}"
        assert call(external_env)['last_deployment'] is None
        call(external_path, 'DELETE', expected=400)
        call(external_path, 'PUT', {'status': 'running'}, 400)
        completed = call(external_path, 'PUT', {'status': 'success'}, schema='deployment')
        assert completed['status'] == 'success' and completed['id'] == external['id']
        assert call(external_env)['last_deployment']['id'] == external['id']
        duplicate = call(deploys, 'POST', external_data | {'status': 'success'}, 201)
        assert duplicate['id'] == external['id']
        call(external_path, 'DELETE', expected=400)
        assert call(external_env + '/stop', 'POST')['state'] == 'stopped'
        newer = call(deploys, 'POST', external_data | {'ref': sha, 'status': 'success'}, 201)
        assert newer['id'] != external['id']

        def reopened():
            current = call(external_env)
            latest = current['last_deployment']
            return current if current['state'] == 'available' and latest and latest['id'] == newer['id'] else None

        assert wait_for(reopened, 'externally created deployment must reopen its environment')
        call(external_path, 'DELETE', expected=204)
        call(external_path, expected=404)
        assert [row['id'] for row in history(environment=external_name)] == [newer['id']]
        check = subprocess.run([env.get('RUBY', 'ruby'), HERE / 'schemas.rb', args.upstream / SCHEMAS],
                               input=json.dumps(contracts), text=True, check=True, stdout=subprocess.PIPE)
        errors = [item for item in json.loads(check.stdout) if item['errors']]
        # The pinned CE schema omits failure_reason from the nested job despite
        # including it in the original endpoint response.
        assert errors == [{
            'route': failure_path, 'schema': 'public_api/v4/deployment.json', 'http': 200,
            'errors': ['value at `/deployable` is not null',
                       'object property at `/deployable/failure_reason` is a disallowed additional property'],
        }], errors
        return {
            'environment_available_before_runner': True,
            'runner_receives_environment_id_slug_tier_url': True,
            'last_success_and_failed_attempt_are_distinct': True,
            'retry_creates_and_cancel_updates_deployment': True,
            'stop_job_stops_environment_without_creating_deployment': True,
            'successful_retry_reopens_environment': True,
            'deployment_list_filter_order_and_pagination_match': True,
            'ci_deployment_history_delete_and_immutable_status': True,
            'external_deployment_status_history_and_deletion_rules': True,
            'original_ce_contract_responses_passed': len(contracts) - len(errors),
            'shared_schema_discrepancy_on_failed_deployable': 'failure_reason',
        }
    finally:
        if args.base:
            call(scope, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if git(args.upstream, 'rev-parse', 'HEAD') != PIN or git(args.upstream, 'diff', 'HEAD', '--', SCHEMAS):
        raise SystemExit('Expected unchanged GitLab CE 19.6.2 schemas')
    with disposable_server(args.base, prefix='ci-deployments-') as (root, env, base, username, token):
        report = exercise(root, env, base, username, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: environment and deployment lifecycle with official GitLab Runner')
