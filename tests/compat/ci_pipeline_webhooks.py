"""Compare project webhook CRUD and Runner pipeline and job delivery on CE and Forge."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import ipaddress
import json
import os
from pathlib import Path
import select
import shlex
import subprocess
import tempfile
from threading import Lock, Thread
import time
from uuid import UUID, uuid4
from urllib.parse import urlsplit

from jsonschema import Draft7Validator, FormatChecker

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, server, smoke

SCHEMA = Path('spec/fixtures/api/schemas/public_api/v4/project_hook.json')


@contextmanager
def receiver(host, retry, observe_raw=None, response_body=b'', paths=('/pipeline',)):
    events, rejected, lock = [], set(), Lock()

    class HookReceiver(BaseHTTPRequestHandler):
        def do_POST(self):
            count = int(self.headers.get('Content-Length', 0))
            if self.path not in paths or not 0 < count <= 1024 * 1024:
                self.send_error(400)
                return
            raw = self.rfile.read(count)
            payload = json.loads(raw)
            kind = payload['object_kind']
            state = (payload['object_attributes']['status'] if kind == 'pipeline'
                     else payload['object_attributes']['action'] if kind == 'issue'
                     else payload['build_status' if kind == 'build' else 'status'])
            case = (self.headers['Idempotency-Key'], state)
            with lock:
                status = 503 if retry and case[1] == 'success' and case not in rejected else 200
                if status == 503:
                    rejected.add(case)
                headers = dict(self.headers)
                events.append((headers, payload, status))
                if observe_raw is not None:
                    observe_raw((headers, raw, status))
            self.send_response(status)
            self.send_header('Content-Length', str(len(response_body)))
            if response_body:
                self.send_header('Content-Type', 'text/plain; charset=utf-8')
            self.end_headers()
            if response_body:
                self.wfile.write(response_body)

        def log_message(self, *_):
            pass

    with ThreadingHTTPServer((host, 0), HookReceiver) as listener:
        thread = Thread(target=listener.serve_forever, daemon=True)
        thread.start()
        try:
            def observed():
                with lock:
                    return events.copy()

            yield f'http://{host}:{listener.server_port}', observed
        finally:
            listener.shutdown()
            thread.join()


@contextmanager
def ce_callback_relay(container, origin):
    address = urlsplit(origin)
    assert ipaddress.IPv4Address(address.hostname).is_private and address.port > 1024
    code = """
server = TCPServer.new('127.0.0.1', 0)
puts server.addr[1]
STDOUT.flush
loop do
  ready = IO.select([server, STDIN]).first
  break if ready.include?(STDIN) && !STDIN.read(1)
  next unless ready.include?(server)
  Thread.new(server.accept) do |client|
    begin
      TCPSocket.open(ARGV[0], Integer(ARGV[1])) do |target|
        upload = Thread.new { IO.copy_stream(client, target); target.close_write }
        begin
          IO.copy_stream(target, client)
        ensure
          upload.kill
        end
      end
    ensure
      client.close
    end
  end
end
"""
    command = ['docker', 'exec', '-i', '-u', 'git', container, '/opt/gitlab/embedded/bin/ruby',
               '-rsocket', '-e', code, address.hostname, str(address.port)]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as relay:
        try:
            assert select.select([relay.stdout], [], [], 10)[0], 'CE callback relay did not start'
            port = int(relay.stdout.readline())
            yield f'http://127.0.0.1:{port}'
        finally:
            relay.stdin.close()
            try:
                relay.wait(timeout=10)
            except subprocess.TimeoutExpired:
                relay.terminate()
                relay.wait(timeout=10)


@contextmanager
def allow_ce_destination(container, origin):
    address = origin.removeprefix('http://')
    host, port = address.split(':')
    assert ipaddress.IPv4Address(host).is_private and int(port) > 1024
    probe = subprocess.run(['docker', 'exec', container, '/opt/gitlab/embedded/bin/curl',
                            '--noproxy', '*', '--silent', '--max-time', '4',
                            '--output', '/dev/null', '--write-out', '%{http_code}', origin + '/probe'],
                           capture_output=True, text=True, check=True)
    assert probe.stdout == '501', 'the stock container could not reach the fixture'

    def change(add):
        command = ['docker', 'exec', '-i', '-e', 'FORGE_QA_WEBHOOK=' + address,
                   '-e', 'FORGE_QA_ALLOW=' + ('1' if add else '0'), container,
                   '/opt/gitlab/bin/gitlab-rails', 'runner', '-e', 'production', '-']
        subprocess.run(command, input="""
abort 'expected the dedicated CE version' unless Gitlab::VERSION == '19.6.2' && !Gitlab.ee?
endpoint = ENV.fetch('FORGE_QA_WEBHOOK')
settings = ApplicationSetting.current
settings.with_lock do
  entries = settings.outbound_local_requests_whitelist
  if ENV.fetch('FORGE_QA_ALLOW') == '1'
    abort 'fixture origin is already allowed' if entries.include?(endpoint)
    entries = entries + [endpoint]
  else
    entries = entries - [endpoint]
  end
  settings.update!(outbound_local_requests_whitelist: entries)
end
Gitlab::CurrentSettings.expire_current_application_settings
""", text=True, check=True)

    change(True)
    try:
        yield
    finally:
        change(False)


def execute_ce_hook(container, callback, hook, pipeline, job=None, *, expected_http=200, event_key=None):
    # Some shared test containers keep a separate worker URL policy. Exercise
    # the real CE sender on the persisted Runner result in a scoped process.
    endpoint = urlsplit(callback)
    assert endpoint.hostname == '127.0.0.1' and endpoint.port > 1024
    command = ['docker', 'exec', '-i', '-u', 'git',
               '-e', f"FORGE_QA_HOOK_ID={hook['id']}", '-e', f"FORGE_QA_PIPELINE_ID={pipeline['id']}",
               '-e', f'FORGE_QA_WEBHOOK_URL={callback}/pipeline', '-e', f'FORGE_QA_HTTP_STATUS={expected_http}']
    if event_key:
        command += ['-e', 'FORGE_QA_EVENT_KEY=' + event_key]
    if job:
        command += ['-e', f"FORGE_QA_JOB_ID={job['id']}", '-e', f"FORGE_QA_JOB_STATUS={job['status']}"]
    command += [container, '/opt/gitlab/bin/gitlab-rails', 'runner', '-e', 'production', '-']
    subprocess.run(command, input="""
abort 'expected the dedicated CE version' unless Gitlab::VERSION == '19.6.2' && !Gitlab.ee?
hook = ProjectHook.find(Integer(ENV.fetch('FORGE_QA_HOOK_ID')))
pipeline = Ci::Pipeline.find(Integer(ENV.fetch('FORGE_QA_PIPELINE_ID')))
expected = ENV.fetch('FORGE_QA_WEBHOOK_URL')
abort 'unexpected hook fixture' unless hook.url == expected && pipeline.project_id == hook.project_id &&
  pipeline.project.path.start_with?('pipeline-hook-')
destination = URI(expected)
if ENV['FORGE_QA_JOB_ID']
  job = pipeline.builds.find(Integer(ENV.fetch('FORGE_QA_JOB_ID')))
  abort 'unexpected job webhook fixture' unless hook.job_events? && job.name == 'pipeline_hook_job' &&
    %w[success failed canceled].include?(job.status) && job.status == ENV.fetch('FORGE_QA_JOB_STATUS')
  payload = Gitlab::DataBuilder::Build.build(job)
  scope = :job_hooks
else
  abort 'unexpected pipeline webhook fixture' unless hook.pipeline_events? && pipeline.success?
  payload = Gitlab::DataBuilder::Pipeline.build(pipeline)
  scope = :pipeline_hooks
end
sender = WebHookService.new(hook, payload, scope, force: true, idempotency_key: ENV['FORGE_QA_EVENT_KEY'])
sender.request_options[:outbound_local_requests_allowlist] = ["#{destination.host}:#{destination.port}"]
result = sender.execute
abort 'stock CE sender did not deliver the callback' unless result.success? &&
  result.payload[:http_status].to_i == Integer(ENV.fetch('FORGE_QA_HTTP_STATUS'))
""", text=True, check=True)


def exercise(args, root, env, base, owner, token, callback, events, schema):
    label = 'pipeline-hook-' + uuid4().hex[:8]
    peer = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'pipeline-hook-peer', env=env).stdout.decode().strip()

    def rest(path, method='GET', data=None, expected=200, credential=token):
        code, value = api(base, credential, path, method, data)
        assert code == expected, (method, path, code, expected)
        return value

    def pipeline_events(pipeline):
        return [row for row in events() if row[1]['object_kind'] == 'pipeline' and
                row[1]['object_attributes']['id'] == pipeline]

    def job_events(pipeline):
        return [row for row in events() if row[1]['object_kind'] == 'build' and row[1]['pipeline_id'] == pipeline]

    project = rest('/projects', 'POST', {
        'name': label, 'visibility': 'private', 'auto_devops_enabled': False,
    }, 201)
    scope, project_path = f"/projects/{project['id']}", project['path_with_namespace']
    hooks = scope + '/hooks'
    try:
        work = root / 'repo'
        smoke.git(env, 'init', '-b', 'main', work)
        marker = b'pipeline-webhook-runner'
        (work / '.gitlab-ci.yml').write_text(f"""workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
pipeline_hook_job:
  tags: ['{label}']
  script: ['echo {marker.decode()}']
""")
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Webhook QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Add webhook fixture job', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + project_path + '.git', 'HEAD:refs/heads/main', cwd=work,
                  credentials=smoke.auth(owner, token))
        wait_for(lambda: api(base, token, scope + '/repository/branches/main')[0] == 200,
                 'webhook fixture branch did not become visible')

        peer_id = rest('/user', credential=peer)['id']
        rest(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 30}, 201)
        denied, _ = api(base, peer, hooks)
        assert denied in (403, 404), denied
        expected = {'name': 'Pipeline fixture', 'push_events': False, 'pipeline_events': True,
                    'job_events': args.job_events}
        old_secret, secret = uuid4().hex, uuid4().hex
        hook = rest(hooks, 'POST', expected | {'url': callback + '/initial', 'token': old_secret}, 201)
        hook_path = hooks + f"/{hook['id']}"
        assert hook['token_present']
        moved = rest(hook_path, 'PUT', {'url': callback + '/pipeline'})
        assert moved['token_present'] is False
        saved = rest(hook_path, 'PUT', {'token': secret})
        assert saved['token_present'] and saved['pipeline_events'] and saved['job_events'] == args.job_events
        listed, = rest(hooks)
        assert listed['id'] == saved['id'] and listed['project_id'] == project['id']
        for value in (hook, moved, saved, listed, rest(hook_path)):
            schema.validate(value)
            assert 'token' not in value and 'signing_token' not in value
        assert rest(hook_path)['enable_ssl_verification'] is True
        rest(hooks, 'POST', expected | {'url': 'file:///invalid-fixture'}, 422)

        pipeline = rest(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
        run_job(root, env, base, token, project['id'], 'main', label, args.runner,
                {'pipeline_hook_job'}, trace_marker=marker, pipeline_source='api')
        if args.ce_inline:
            execute_ce_hook(args.container, callback, saved, pipeline)
        wait_for(lambda: any(body['object_attributes']['status'] == 'success' and status == 200
                             for _, body, status in pipeline_events(pipeline['id'])),
                 'completed pipeline hook was not delivered')
        completed = [row for row in pipeline_events(pipeline['id']) if row[1]['object_attributes']['status'] == 'success']
        headers, data, _ = completed[-1]
        headers = {key.lower(): value for key, value in headers.items()}
        assert headers['x-gitlab-event'] == 'Pipeline Hook' and headers['x-gitlab-token'] == secret
        assert headers['idempotency-key'] == headers['webhook-id']
        UUID(headers['x-gitlab-webhook-uuid'])
        int(headers['webhook-timestamp'])
        assert data['object_kind'] == 'pipeline'
        assert data['project']['id'] == project['id'] and data['project']['path_with_namespace'] == project_path
        assert data['user']['username'] == owner
        attrs = data['object_attributes']
        assert (attrs['id'], attrs['sha'], attrs['source'], attrs['ref'], attrs['tag']) == (
            pipeline['id'], sha, 'api', 'main', False)
        assert attrs['url'].endswith('/-/pipelines/' + str(pipeline['id']))
        assert [(job['name'], job['status']) for job in data['builds']] == [('pipeline_hook_job', 'success')]
        result = {}
        if args.job_events:
            job, = rest(scope + f"/pipelines/{pipeline['id']}/jobs")
            if args.ce_inline:
                execute_ce_hook(args.container, callback, saved, pipeline, job)
            wait_for(lambda: any(body['build_status'] == 'success' and status == 200
                                 for _, body, status in job_events(pipeline['id'])),
                     'completed job hook was not delivered')
            observed = job_events(pipeline['id'])
            job_headers, body, _ = [row for row in observed if row[1]['build_status'] == 'success'][-1]
            job_headers = {key.lower(): value for key, value in job_headers.items()}
            assert job_headers['x-gitlab-event'] == 'Job Hook' and job_headers['x-gitlab-token'] == secret
            assert job_headers['idempotency-key'] == job_headers['webhook-id']
            assert (body['build_id'], body['build_name'], body['build_stage']) == (job['id'], job['name'], job['stage'])
            assert (body['ref'], body['tag'], body['sha'], body['retries_count']) == ('main', False, sha, 0)
            assert body['project_id'] == project['id'] and body['project']['path_with_namespace'] == project_path
            assert body['user']['username'] == owner
            assert (body['commit']['id'], body['commit']['sha']) == (pipeline['id'], sha)
            assert body['build_allow_failure'] is False, body['build_allow_failure']
            assert body['build_failure_reason'] == 'unknown_failure', body['build_failure_reason']
            assert body['build_started_at_iso'] and body['build_finished_at_iso']
            assert body['build_duration'] >= 0 and body['build_queued_duration'] >= 0
            if not args.base:
                assert [(item['build_status'], code) for _, item, code in observed] == [
                    ('created', 200), ('pending', 200), ('running', 200), ('success', 200),
                ]
                assert body['runner']['runner_type'] == 'project_type' and body['runner']['tags'] == [label]
                assert body['repository']['git_http_url'] == base + '/' + project_path + '.git'

            disabled = rest(hook_path, 'PUT', {'job_events': False})
            schema.validate(disabled)
            assert not disabled['job_events'] and disabled['pipeline_events'] and disabled['token_present']
            next_pipeline = rest(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
            run_job(root, env, base, token, project['id'], 'main', label, args.runner,
                    {'pipeline_hook_job'}, trace_marker=marker, pipeline_source='api')
            if args.ce_inline:
                execute_ce_hook(args.container, callback, disabled, next_pipeline)
            wait_for(lambda: any(item['object_attributes']['status'] == 'success' and code == 200
                                 for _, item, code in pipeline_events(next_pipeline['id'])),
                     'disabling job events also stopped pipeline delivery')
            assert not job_events(next_pipeline['id'])
            result = {'real_runner_completion_delivers_job_hook': True,
                      'disabling_job_events_preserves_pipeline_delivery': True,
                      'job_status_snapshots_delivered': True if not args.base else None}

        rest(hook_path, 'DELETE', expected=204)
        rest(hook_path, expected=404)
        later = rest(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
        if not args.base:
            committed = smoke.run(
                'psql', env['DATABASE_URL'], '-Atc', 'SELECT count(*) FROM pipeline_webhook_deliveries',
                env=env,
            ).stdout.decode().strip()
            assert committed == '0'
        time.sleep(1)
        assert not pipeline_events(later['id']) and not job_events(later['id'])
        return {'project_hook_crud_passes_original_schema': True,
                'developer_cannot_manage_hooks': denied,
                'url_update_clears_token_and_token_stays_out_of_responses': True,
                'real_runner_completion_delivers_pipeline_hook': True,
                'deleting_hook_stops_subsequent_pipeline_delivery': True,
                'delivery_mode': 'ce_inline' if args.ce_inline else 'background_worker'} | result
    finally:
        rest(scope, 'DELETE', expected=202)


def exercise_attempts(args, root, env, base, owner, token, callback, events, schema):
    label = 'pipeline-hook-attempts-' + uuid4().hex[:8]
    peer = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'job-webhook-retry-peer', env=env).stdout.decode().strip()

    def rest(path, method='GET', data=None, expected=200, credential=token):
        code, body = api(base, credential, path, method, data)
        assert code == expected, (method, path, code, expected)
        return body

    project = rest('/projects', 'POST', {'name': label, 'visibility': 'private', 'auto_devops_enabled': False}, 201)
    scope = f"/projects/{project['id']}"
    fixture = root / 'succeed'
    work = root / 'repo'
    marker = b'job-webhook-attempt-runner'
    try:
        peer_user = rest('/user', credential=peer)
        rest(scope + '/members', 'POST', {'user_id': peer_user['id'], 'access_level': 40}, 201)
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(f"""workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
pipeline_hook_job:
  tags: ['{label}']
  script:
    - echo {marker.decode()}
    - {json.dumps('test -f ' + shlex.quote(str(fixture)))}
    - 'if [ "${{BLOCK_FOR_CANCEL:-}}" = 1 ]; then sleep 80; echo unexpected-job-completion; fi'
  after_script:
    - echo webhook-cleanup-$CI_JOB_STATUS
""")
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Webhook QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Check webhook delivery for failed and retried jobs', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        project_path = project['path_with_namespace']
        smoke.git(env, 'push', base + '/' + project_path + '.git', 'HEAD:refs/heads/main', cwd=work,
                  credentials=smoke.auth(owner, token))
        wait_for(lambda: api(base, token, scope + '/repository/branches/main')[0] == 200,
                 'webhook fixture branch did not become visible')

        secret = uuid4().hex
        hook = rest(scope + '/hooks', 'POST', {'url': callback + '/pipeline', 'job_events': True,
                    'pipeline_events': False, 'push_events': False, 'token': secret}, 201)
        schema.validate(hook)
        assert hook['job_events'] and not hook['pipeline_events'] and hook['token_present']

        def snapshots(job):
            return [row for row in events() if row[1]['object_kind'] == 'build' and row[1]['build_id'] == job['id']]

        def terminal(pipeline, job, retries, reason, username, previous_states):
            if args.ce_inline:
                execute_ce_hook(args.container, callback, hook, pipeline, job)
            state = job['status']
            wait_for(lambda: any(item['build_status'] == state and code == 200
                                 for _, item, code in snapshots(job)), f'{state} job hook did not arrive')
            observed = snapshots(job)
            raw_headers, item, _ = [row for row in observed if row[1]['build_status'] == state and row[2] == 200][-1]
            headers = {key.lower(): value for key, value in raw_headers.items()}
            assert headers['x-gitlab-event'] == 'Job Hook' and headers['x-gitlab-token'] == secret
            assert headers['idempotency-key'] == headers['webhook-id']
            assert (item['build_id'], item['build_status'], item['retries_count']) == (job['id'], state, retries)
            assert item['build_failure_reason'] == reason, item['build_failure_reason']
            assert item['user']['username'] == username, item['user']['username']
            assert (item['pipeline_id'], item['commit']['id'], item['sha'], item['ref']) == (
                pipeline['id'], pipeline['id'], sha, 'main')
            if state == 'canceled':
                assert bool(item['build_started_at_iso']) == ('running' in previous_states)
            if not args.base:
                actual = [(body['build_status'], code) for _, body, code in observed]
                assert actual == [(status, 200) for status in [*previous_states, state]], actual
                assert {body['retries_count'] for _, body, _ in observed} == {retries}
            return item

        pipeline = rest(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
        pipeline_path = scope + f"/pipelines/{pipeline['id']}"
        run_job(root, env, base, token, project['id'], 'main', label, args.runner, {'pipeline_hook_job'},
                trace_marker=marker, pipeline_source='api', expected_status='failed')
        wait_for(lambda: rest(pipeline_path)['status'] == 'failed', 'pipeline did not fail')
        original, = rest(pipeline_path + '/jobs')
        original_payload = terminal(pipeline, original, 0, 'script_failure', owner, ['created', 'pending', 'running'])

        fixture.touch()
        retried = rest(scope + f"/jobs/{original['id']}/retry", 'POST', expected=201, credential=peer)
        assert retried['id'] != original['id']
        run_job(root, env, base, token, project['id'], 'main', label, args.runner, {'pipeline_hook_job'},
                trace_marker=marker, pipeline_source='api')
        wait_for(lambda: rest(pipeline_path)['status'] == 'success', 'retried pipeline did not complete')
        current, = rest(pipeline_path + '/jobs')
        assert current['id'] == retried['id']
        terminal(pipeline, current, 1, 'unknown_failure', peer_user['username'], ['created', 'pending', 'running'])
        assert [item for _, item, code in snapshots(original) if item['build_status'] == 'failed' and code == 200][-1] == original_payload
        assert {job['id']: job['status'] for job in rest(pipeline_path + '/jobs?include_retried=true')} == {
            original['id']: 'failed', current['id']: 'success'}

        pending = rest(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)

        def pending_job():
            job, = rest(scope + f"/pipelines/{pending['id']}/jobs")
            return job if job['status'] == 'pending' else None

        queued = wait_for(pending_job, 'job did not become pending before cancellation')
        same_job = rest(scope + f"/jobs/{queued['id']}/cancel", 'POST', expected=201)
        assert same_job['id'] == queued['id'] and same_job['status'] == 'canceled'
        terminal(pending, same_job, 0, 'unknown_failure', owner, ['created', 'pending'])

        active = rest(scope + '/pipeline', 'POST', {'ref': 'main', 'variables': [
            {'key': 'BLOCK_FOR_CANCEL', 'value': '1'}]}, 201)
        active_path = scope + f"/pipelines/{active['id']}"
        executing, = rest(active_path + '/jobs')
        job_path = scope + f"/jobs/{executing['id']}"

        def trace():
            code, data = smoke.api(base, '/api/v4' + job_path + '/trace', 'Bearer ' + token)
            return data if code == 200 else b''

        with ThreadPoolExecutor(max_workers=1) as executor:
            runner = executor.submit(run_job, root, env, base, token, project['id'], 'main', label, args.runner,
                                     {'pipeline_hook_job'}, trace_marker=b'webhook-cleanup-canceled',
                                     pipeline_source='api', expected_status='canceled')
            wait_for(lambda: rest(job_path)['status'] == 'running' and marker in trace(),
                     'Runner did not start the cancellation fixture', timeout=45)
            response = rest(job_path + '/cancel', 'POST', expected=201)
            assert response['status'] in ('canceling', 'canceled')
            runner.result()
        wait_for(lambda: rest(active_path)['status'] == 'canceled', 'running job was not canceled')
        output = trace()
        assert b'webhook-cleanup-canceled' in output and b'unexpected-job-completion' not in output.splitlines()
        terminal(active, rest(job_path), 0, 'unknown_failure', owner, ['created', 'pending', 'running'])

        assert all(body['object_kind'] == 'build' for _, body, _ in events())
        return {'delivery_mode': 'ce_inline' if args.ce_inline else 'background_worker',
                'failed_runner_job': {'build_failure_reason': 'script_failure', 'retries_count': 0},
                'retry_new_id': {'build_failure_reason': 'unknown_failure', 'retries_count': 1,
                                 'uses_retrying_maintainer': True},
                'canceled_pending_job': {'build_failure_reason': 'unknown_failure', 'retries_count': 0},
                'canceled_running_job': {'build_failure_reason': 'unknown_failure', 'after_script_completed': True},
                'original_failed_attempt_unchanged': True, 'job_only_hook_passes_original_schema': True}
    finally:
        rest(scope, 'DELETE', expected=202)


def exercise_children(args, root, env, base, owner, token, callback, events, schema):
    label = 'pipeline-hook-children-' + uuid4().hex[:8]

    def rest(path, method='GET', data=None, expected=200):
        code, body = api(base, token, path, method, data)
        assert code == expected, (method, path, code, expected)
        return body

    project = rest('/projects', 'POST', {'name': label, 'visibility': 'private', 'auto_devops_enabled': False}, 201)
    scope = f"/projects/{project['id']}"
    work = root / 'repo'
    stages = (
        ('.gitlab-ci.yml', 'api', 'root', 'ci/child.yml'),
        ('ci/child.yml', 'parent_pipeline', 'child', 'ci/grandchild.yml'),
        ('ci/grandchild.yml', 'parent_pipeline', 'grandchild', None),
    )
    try:
        smoke.git(env, 'init', '-b', 'main', work)
        (work / 'ci').mkdir()
        for file, source, suffix, next_file in stages:
            yaml = f"""workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "{source}"'
stages: [verify, trigger]
pipeline_hook_job:
  stage: verify
  tags: ['{label}-{suffix}']
  script:
    - test "$CI_PIPELINE_SOURCE" = {source}
    - test "$(git rev-parse HEAD)" = "$CI_COMMIT_SHA"
    - echo job-hook-{suffix}
"""
            if next_file:
                yaml += f"""next-pipeline:
  stage: trigger
  trigger:
    include:
      - local: {next_file}
    strategy: mirror
"""
            (work / file).write_text(yaml)
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=Webhook QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Verify Job Hook ancestry across nested pipelines', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', cwd=work, credentials=smoke.auth(owner, token))
        wait_for(lambda: api(base, token, scope + '/repository/branches/main')[0] == 200,
                 'webhook fixture branch did not become visible')

        secret = uuid4().hex
        hook = rest(scope + '/hooks', 'POST', {'url': callback + '/pipeline', 'job_events': True,
                    'pipeline_events': False, 'push_events': False, 'token': secret}, 201)
        schema.validate(hook)
        assert hook['job_events'] and not hook['pipeline_events']
        pipeline = root_pipeline = rest(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
        parent = None
        bridges = set()

        def received(job_id):
            return [row for row in events() if row[1]['object_kind'] == 'build' and row[1]['build_id'] == job_id]

        for _, source, suffix, next_file in stages:
            pipeline_id = pipeline['id']
            path = scope + f'/pipelines/{pipeline_id}'
            marker = f'job-hook-{suffix}'.encode()
            run_job(root, env, base, token, project['id'], 'main', f'{label}-{suffix}', args.runner,
                    {'pipeline_hook_job'}, trace_marker=marker, pipeline_source=source)
            job, = rest(path + '/jobs')
            assert job['status'] == 'success'
            if args.ce_inline:
                execute_ce_hook(args.container, callback, hook, pipeline, job)
            wait_for(lambda: any(body['build_status'] == 'success' and code == 200
                                 for _, body, code in received(job['id'])), f'{suffix} job hook did not arrive')
            observed = received(job['id'])
            terminal = [row for row in observed if row[1]['build_status'] == 'success' and row[2] == 200][-1]
            headers = {name.lower(): value for name, value in terminal[0].items()}
            assert headers['x-gitlab-event'] == 'Job Hook' and headers['x-gitlab-token'] == secret
            if not args.base:
                assert [(body['build_status'], code) for _, body, code in observed] == [
                    ('created', 200), ('pending', 200), ('running', 200), ('success', 200),
                ]
            samples = [terminal] if args.base else observed
            for _, body, _ in samples:
                assert (body['pipeline_id'], body['commit']['id'], body['sha'], body['ref']) == (
                    pipeline_id, pipeline_id, sha, 'main')
                if parent:
                    assert body['source_pipeline'] == parent, body.get('source_pipeline')
                else:
                    assert 'source_pipeline' not in body
            if next_file:
                def linked_bridge():
                    bridge, = rest(path + '/bridges')
                    return bridge if bridge['downstream_pipeline'] else None

                bridge = wait_for(linked_bridge, f'{suffix} did not create its child pipeline')
                bridges.add(bridge['id'])
                parent = {'pipeline_id': pipeline_id, 'job_id': bridge['id'], 'project': {
                    field: project[field] for field in ('id', 'path_with_namespace', 'web_url')
                }}
                pipeline = bridge['downstream_pipeline']
                assert pipeline['source'] == 'parent_pipeline' and pipeline['sha'] == sha

        wait_for(lambda: rest(scope + f"/pipelines/{root_pipeline['id']}")['status'] == 'success',
                 'root pipeline did not finish after both children completed')
        assert not any(body['build_id'] in bridges for _, body, _ in events())
        return {'delivery_mode': 'ce_inline' if args.ce_inline else 'background_worker',
                'official_runner_executed_root_child_and_grandchild': True,
                'root_job_omits_source_pipeline': True, 'child_uses_immediate_parent_job_and_pipeline': True,
                'grandchild_uses_child_instead_of_root_pipeline': True, 'trigger_jobs_omitted': True,
                'ancestry_present_in_created_pending_running_and_success': True if not args.base else None}
    finally:
        rest(scope, 'DELETE', expected=202)


def run_fixture(args, run, *, observe_raw=None, response_body=b'', retry=False, paths=('/pipeline',)):
    assert not args.ce_inline or args.base
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    git(args.upstream, 'diff', '--quiet', 'HEAD', '--', SCHEMA)
    schema = Draft7Validator(json.loads((args.upstream / SCHEMA).read_text()),
                             format_checker=FormatChecker())
    with receiver(args.callback_host, retry, observe_raw, response_body, paths) as (callback, events):
        with tempfile.TemporaryDirectory(prefix='pipeline-webhook-') as temporary:
            root, env = Path(temporary), os.environ.copy()
            env['FORGE_WEBHOOK_LOCAL_ORIGINS'] = callback
            with server(root, env, args.base) as (base, owner, token):
                with ExitStack() as connection:
                    destination = callback
                    if args.base:
                        assert args.container and args.callback_host != '127.0.0.1'
                        if args.ce_inline:
                            destination = connection.enter_context(ce_callback_relay(args.container, callback))
                        connection.enter_context(allow_ce_destination(args.container, destination))
                    return run(args, root, env, base, owner, token, destination, events, schema)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with owner and peer credentials')
    parser.add_argument('--container', help='Dedicated CE container for the scoped callback allowlist')
    parser.add_argument('--ce-inline', action='store_true',
                        help='Use the stock CE sender in a fixture process on the persisted Runner result')
    scenario = parser.add_mutually_exclusive_group()
    scenario.add_argument('--job-events', action='store_true', help='Verify job delivery and independent event flags')
    scenario.add_argument('--job-attempts', action='store_true', help='Verify failed, retried and canceled job delivery')
    scenario.add_argument('--job-children', action='store_true', help='Verify source pipeline metadata on nested jobs')
    parser.add_argument('--callback-host', default='127.0.0.1')
    for name in ('upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    if args.job_attempts:
        run = exercise_attempts
    elif args.job_children:
        run = exercise_children
    else:
        run = exercise
    args.output.write_text(json.dumps(run_fixture(args, run), indent=2) + '\n')
