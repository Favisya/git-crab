"""Compare deployment events on pinned GitLab CE and the Rust server with a real Runner."""
import argparse
from datetime import datetime
import json
from pathlib import Path
import subprocess
from urllib.parse import urlsplit
from uuid import uuid4

from ci_deployments import wait_for
from ci_pipeline_webhooks import run_fixture
from ci_rules import run_job
from run import api, git, smoke


def send_ce_deployments(container, callback, hook, deployments):
    endpoint = urlsplit(callback)
    assert endpoint.hostname == '127.0.0.1' and endpoint.port > 1024
    command = ['docker', 'exec', '-i', '-u', 'git', '-e', f"FORGE_QA_HOOK_ID={hook['id']}",
               '-e', 'FORGE_QA_DEPLOYMENTS=' + json.dumps({row['id']: row['status'] for row in deployments}),
               '-e', 'FORGE_QA_CALLBACK=' + callback + '/pipeline', container,
               '/opt/gitlab/bin/gitlab-rails', 'runner', '-e', 'production', '-']
    subprocess.run(command, input="""
abort 'expected the dedicated CE version' unless Gitlab::VERSION == '19.6.2' && !Gitlab.ee?
hook = ProjectHook.find(Integer(ENV.fetch('FORGE_QA_HOOK_ID')))
expected = ENV.fetch('FORGE_QA_CALLBACK')
abort 'unexpected deployment webhook fixture' unless hook.deployment_events? && hook.url == expected &&
  hook.project.path.start_with?('deployment-hook-')
destination = URI(expected)
JSON.parse(ENV.fetch('FORGE_QA_DEPLOYMENTS')).each do |id, status|
  deployment = hook.project.deployments.find(Integer(id))
  abort 'unexpected deployment fixture state' unless %w[blocked success failed canceled].include?(status) &&
    deployment.status == status && (deployment.deployable.nil? || deployment.deployable.name == 'deploy')
  payload = Gitlab::DataBuilder::Deployment.build(deployment, status, deployment.finished_at || deployment.updated_at)
  sender = WebHookService.new(hook, payload, :deployment_hooks, force: true)
  sender.request_options[:outbound_local_requests_allowlist] = ["#{destination.host}:#{destination.port}"]
  result = sender.execute
  abort 'stock CE sender did not deliver the callback' unless result.success? && result.payload[:http_status].to_i == 200
end
""", text=True, check=True)


def exercise(args, root, env, base, owner, token, callback, events, schema):
    label = 'deployment-hook-' + uuid4().hex[:8]
    title = 'Exercise deployment lifecycle hooks'
    external_url = 'https://example.invalid/deployment-hook'
    trace_marker = b'deployment-hook-runner'

    def rest(path, method='GET', data=None, expected=200):
        status, body = api(base, token, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    project = rest('/projects', 'POST', {'name': label, 'visibility': 'private', 'auto_devops_enabled': False}, 201)
    scope = f"/projects/{project['id']}"
    work = root / 'repo'
    secret = uuid4().hex
    try:
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(f"""workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
deploy:
  tags: ['{label}']
  environment:
    name: staging
    deployment_tier: staging
    url: {external_url}
  rules:
    - if: '$DEPLOY_OUTCOME == "manual"'
      when: manual
      allow_failure: false
    - when: on_success
  script:
    - echo {trace_marker.decode()}
    - test "$DEPLOY_OUTCOME" != failed
""")
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Deployment QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', title, cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', cwd=work, credentials=smoke.auth(owner, token))
        wait_for(lambda: api(base, token, scope + '/repository/branches/main')[0] == 200,
                 'deployment fixture branch did not become visible')

        hook = rest(scope + '/hooks', 'POST', {'url': callback + '/pipeline', 'deployment_events': True,
                    'pipeline_events': False, 'job_events': False, 'push_events': False, 'token': secret}, 201)
        hook_path = scope + f"/hooks/{hook['id']}"
        schema.validate(hook)
        assert hook['deployment_events'] and hook['token_present']
        assert rest(hook_path)['deployment_events']

        def start(outcome):
            pipeline = rest(scope + '/pipeline', 'POST', {'ref': 'main', 'variables': [
                {'key': 'DEPLOY_OUTCOME', 'value': outcome}]}, 201)
            job, = rest(scope + f"/pipelines/{pipeline['id']}/jobs")
            return job['id']

        def deployment_for(job_id, state):
            return wait_for(lambda: next((row for row in rest(scope + '/deployments?status=' + state)
                if row['deployable']['id'] == job_id), None), f'deployment did not reach {state}')

        deployed = []
        for status in ('success', 'failed'):
            job_id = start(status)
            run_job(root, env, base, token, project['id'], 'main', label, args.runner, {'deploy'},
                    trace_marker=trace_marker, pipeline_source='api', expected_status=status)
            deployed.append(deployment_for(job_id, status))
        environment = wait_for(lambda: next((row for row in rest(scope + '/environments')
            if row['name'] == 'staging' and row['external_url'] == external_url), None),
            'success did not publish the environment URL')
        manual_job = start('manual')
        blocked = deployment_for(manual_job, 'blocked')
        if args.ce_inline:
            send_ce_deployments(args.container, callback, hook, [*deployed, blocked])

        def delivered(row, expected_url=external_url):
            def received():
                return [item for item in events() if item[1]['object_kind'] == 'deployment'
                        and item[1]['deployment_id'] == row['id']]

            state = row['status']
            wait_for(lambda: any(item['status'] == state and code == 200 for _, item, code in received()),
                     f'deployment {state} hook was not delivered')
            matches = [item for item in received() if item[1]['status'] == state]
            raw_headers, body, _ = [item for item in matches if item[2] == 200][-1]
            headers = {key.lower(): value for key, value in raw_headers.items()}
            assert (headers['x-gitlab-event'], headers['x-gitlab-token']) == ('Deployment Hook', secret)
            assert headers['idempotency-key'] == headers['webhook-id']
            assert datetime.fromisoformat(body['status_changed_at']).tzinfo is not None
            job_id = row['deployable']['id'] if row['deployable'] else None
            assert (body['deployable_id'], body['ref'], body['short_sha']) == (job_id, 'main', sha[:8])
            assert (body['environment'], body['environment_tier'], body['environment_slug'],
                    body['environment_external_url']) == ('staging', 'staging', environment['slug'], expected_url)
            assert body['commit_title'] == title and body['commit_url'].endswith('/-/commit/' + sha)
            if job_id is None:
                assert body['deployable_url'] is None
            else:
                assert body['deployable_url'].endswith('/-/jobs/' + str(job_id))
            assert body['user']['username'] == owner and body['user_url'].endswith('/' + owner)
            assert body['project']['id'] == project['id'] and body['project']['web_url'] == project['web_url']
            return [(item['status'], code) for _, item, code in received()]

        success_events = delivered(deployed[0], external_url if args.ce_inline else None)
        if not args.ce_inline:
            def first_running_deployment():
                return next((body for _, body, code in events() if body['deployment_id'] == deployed[0]['id']
                             and body['status'] == 'running' and code == 200), None)

            first_running = wait_for(first_running_deployment, 'the first running deployment hook did not arrive')
            assert first_running['environment_external_url'] is None
        failure_events = delivered(deployed[1])
        delivered(blocked)
        rest(scope + f'/jobs/{manual_job}/cancel', 'POST', expected=201)
        canceled = deployment_for(manual_job, 'canceled')
        assert canceled['id'] == blocked['id']
        if args.ce_inline:
            send_ce_deployments(args.container, callback, hook, [canceled])
        canceled_events = delivered(canceled)
        if not args.base:
            assert success_events == [('running', 200), ('success', 200)]
            assert failure_events == [('running', 200), ('failed', 200)]
            assert canceled_events == [('blocked', 200), ('canceled', 200)]
        external = rest(scope + '/deployments', 'POST', {
            'environment': 'staging', 'sha': sha, 'ref': 'main', 'tag': False, 'status': 'running',
        }, 201)
        assert external['deployable'] is None
        external = rest(scope + f"/deployments/{external['id']}", 'PUT', {'status': 'success'})
        if args.ce_inline:
            send_ce_deployments(args.container, callback, hook, [external])
        external_events = delivered(external)
        if not args.base:
            assert external_events == [('running', 200), ('success', 200)]
        disabled = rest(hook_path, 'PUT', {'deployment_events': False, 'job_events': True})
        schema.validate(disabled)
        assert not disabled['deployment_events'] and disabled['job_events'] and disabled['token_present']
        return {'delivery_mode': 'ce_inline' if args.ce_inline else 'background_worker',
                'runner_success_and_failure_deployments_delivered': True, 'blocked_then_canceled_same_id': True,
                'environment_commit_user_and_job_metadata_match': True, 'independent_deployment_rest_flag': True,
                'external_deployment_delivered_without_a_ci_job': True,
                'first_deployment_hook_uses_previously_published_url': True if not args.ce_inline else None,
                'running_events_delivered': True if not args.base else None}
    finally:
        rest(scope, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with an owner credential')
    parser.add_argument('--container', help='Dedicated CE container for the scoped callback allowlist')
    parser.add_argument('--callback-host', default='127.0.0.1')
    parser.add_argument('--ce-inline', action='store_true', help='Use the stock CE sender on persisted deployments')
    for name in ('upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    args.output.write_text(json.dumps(run_fixture(args, exercise), indent=2) + '\n')
