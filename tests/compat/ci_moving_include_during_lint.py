"""Check CI Lint and pipeline compilation when a private template branch moves.

By default, start disposable Forge with FORGE_BIN and PostgreSQL. For stock CE,
pass --base and --ce-container for the same disposable instance, with QA_USERNAME
and QA_TOKEN for a project creator. The CE gate is confined to a Rails runner.
With --runner, create persisted pipelines from Git and execute their jobs.
"""

import argparse
from base64 import b64encode
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlsplit
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, server, smoke


WRAPPER = '''
import os
from pathlib import Path
import subprocess
import sys
import time

real_git = {real_git!r}
args = sys.argv[1:]
root = Path(__file__).parent
if args[:1] != ['--git-dir'] or args[2:] != ['show-ref', '--verify', '--hash', '--', {ref!r}]:
    os.execv(real_git, [real_git, *args])
try:
    (root / 'armed').unlink()
except FileNotFoundError:
    os.execv(real_git, [real_git, *args])
sha = subprocess.check_output([real_git, *args])
pending = root / 'pending'
pending.write_bytes(sha)
pending.replace(root / 'entered')
deadline = time.monotonic() + 12
while not (root / 'released').exists():
    if time.monotonic() >= deadline:
        raise SystemExit('Timed out waiting for the template branch update')
    time.sleep(.025)
sys.stdout.buffer.write(sha)
'''


CE_COMPILE = '''
require 'base64'
fixture = JSON.parse(Base64.strict_decode64('%s'))
project = Project.find(fixture.fetch('consumer_id'))
abort 'CE container does not match the HTTP fixture' unless project.full_path == fixture.fetch('consumer_path')
actor = project.creator
armed = true
$stdout.sync = true
Gitlab::Ci::Config::External::File::Project.prepend(Module.new do
  define_method(:sha) do
    sha = super()
    if armed && project_name == fixture.fetch('library_path') && ref_name == fixture.fetch('ref') && location == 'seed.yml'
      armed = false
      puts "COMPILE_GATE:#{sha}"
      abort 'Timed out waiting for the template branch update' unless IO.select([$stdin], nil, nil, 16) && $stdin.gets == "continue\\n"
    end
    sha
  end
  private :sha
end)
Gitlab::SafeRequestStore.ensure_request_store do
  if fixture.fetch('pipeline')
    result = Ci::CreatePipelineService.new(project, actor, ref: 'main')
      .execute(:api, ignore_skip_ci: true, save_on_errors: false, inputs: {})
    abort "Could not create fixture pipeline: #{result.message}" unless result.success? && result.payload.persisted?
    response = { id: result.payload.id }
  else
    result = Gitlab::Ci::Lint.new(project: project, current_user: actor, surface: :rest_post)
      .legacy_validate(fixture.fetch('content'), dry_run: true, ref: 'main')
    response = API::Entities::Ci::Lint::Result.represent(result, current_user: actor, include_jobs: true)
  end
  puts "COMPILE_RESULT:#{response.to_json}"
end
'''


def forge_gate(root, label, env):
    gate = root / 'git-gate'
    gate.mkdir()
    real_git = shutil.which('git', path=env['PATH'])
    assert real_git, 'Git must be in PATH'
    wrapper = gate / 'git'
    wrapper.write_text(f'#!{sys.executable}\n' + WRAPPER.format(real_git=real_git, ref=f'refs/heads/{label}'))
    wrapper.chmod(0o700)
    return gate, env | {'PATH': f"{gate}{os.pathsep}{env['PATH']}"}


def forge_compile(gate, old, move, compile_config):
    (gate / 'armed').touch(exist_ok=False)
    entered = gate / 'entered'

    with ThreadPoolExecutor(max_workers=1) as worker:
        pending = worker.submit(compile_config)

        def resolved():
            if entered.exists():
                return entered.read_text().strip()
            if pending.done():
                result = pending.result()
                raise AssertionError(f'CI compilation finished before the Git gate: {result.get("errors")}')
            return None

        try:
            assert wait_for(resolved, 'Forge did not reach the Git gate', timeout=20) == old
            move()
        finally:
            (gate / 'released').touch()
        return pending.result(timeout=30)


def ce_compile(container, fixture, old, move):
    data = b64encode(json.dumps(fixture).encode()).decode()
    command = ['docker', 'exec', '-i', container, '/opt/gitlab/bin/gitlab-rails', 'runner', CE_COMPILE % data]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0) as runner:
        try:
            deadline = time.monotonic() + 90
            while select.select([runner.stdout], [], [], max(0, deadline - time.monotonic()))[0]:
                line = runner.stdout.readline()
                if not line or line.startswith(b'COMPILE_GATE:'):
                    break
            else:
                line = b''
            assert line.strip() == f'COMPILE_GATE:{old}'.encode(), f'CE compiler gate: {line!r}'
            move()
            output, _ = runner.communicate(b'continue\n', timeout=30)
            assert runner.returncode == 0, f'CE compilation runner exited with status {runner.returncode}'
        finally:
            if runner.poll() is None:
                runner.kill()
    result, = (line.removeprefix(b'COMPILE_RESULT:') for line in output.splitlines()
               if line.startswith(b'COMPILE_RESULT:'))
    return json.loads(result)


def exercise(root, env, base, actor, token, label, ce_container, gate, runner):
    def call(path, method='GET', data=None, expected=200):
        status, body = api(base, token, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    def commit(work, label):
        smoke.git(env, 'add', '--all', cwd=work)
        smoke.git(env, '-c', 'user.name=CI Include QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', label, cwd=work)
        return git(work, 'rev-parse', 'HEAD')

    def push(work, project, ref, skip_ci=False):
        options = ['-o', 'ci.skip'] if skip_ci else []
        smoke.git(env, 'push', *options, f"{base}/{project['path_with_namespace']}.git", f'HEAD:{ref}',
                  credentials=smoke.auth(actor, token), cwd=work)

    with ExitStack() as cleanup:
        def project(suffix):
            created = call('/projects', 'POST', {'name': f'{label}-{suffix}', 'visibility': 'private',
                           'auto_devops_enabled': False, 'default_branch': 'main'}, 201)
            path = f"/projects/{created['id']}"
            cleanup.callback(call, path, 'DELETE', expected=202)
            return created, path

        library, library_api = project('library')
        consumer, consumer_api = project('consumer')
        work = root / 'library'
        smoke.git(env, 'init', '-b', 'main', work)
        ref = f'refs/heads/{label}'

        def publish_files(version):
            for name in ('seed', 'leaf'):
                job = {'script': f'echo {label}-{version}-{name}'}
                if runner:
                    job['tags'] = [f'{label}-{version}']
                (work / f'{name}.yml').write_text(json.dumps({f'{name}_{version}': job}))
            return commit(work, f'Template version {version}')

        def branch_ready(sha):
            def visible():
                code, branch = api(base, token, f'{library_api}/repository/branches/{label}')
                return code == 200 and branch['commit']['id'] == sha

            wait_for(visible, f'Template branch did not reach {sha}', timeout=8)

        old = publish_files('old')
        push(work, library, 'refs/heads/main')
        push(work, library, ref)
        branch_ready(old)
        new = publish_files('new')

        def move():
            push(work, library, ref)
            branch_ready(new)

        def include(name):
            return {'project': library['path_with_namespace'], 'ref': ref, 'file': f'/{name}.yml'}

        checkout = root / 'consumer'
        smoke.git(env, 'init', '-b', 'main', checkout)
        (checkout / 'late.yml').write_text(json.dumps({'include': include('leaf')}))
        config = {'include': [include('seed'), {'local': '/late.yml'}]}
        if runner:
            config['workflow'] = {'rules': [{'if': '$CI_PIPELINE_SOURCE == "api"'}]}
            (checkout / '.gitlab-ci.yml').write_text(json.dumps(config))
        consumer_sha = commit(checkout, 'Read the second template from a nested local include')
        push(checkout, consumer, 'refs/heads/main', skip_ci=bool(runner))
        content = json.dumps(config)
        gate_mode = 'ce_process_local_compiler' if ce_container else 'forge_http_git_subprocess'

        def lint():
            return call(consumer_api + '/ci/lint', 'POST', {
                'content': content, 'dry_run': True, 'ref': 'main', 'include_jobs': True})

        def create_pipeline():
            return call(consumer_api + '/pipeline', 'POST', {'ref': 'main'}, 201)

        def compile_while_moving(compile_config):
            if not ce_container:
                return forge_compile(gate, old, move, compile_config)
            return ce_compile(ce_container, {
                'consumer_id': consumer['id'], 'consumer_path': consumer['path_with_namespace'],
                'library_path': library['path_with_namespace'].lower(), 'content': content, 'ref': ref,
                'pipeline': bool(runner),
            }, old, move)

        if runner:
            def verify_pipeline(pipeline, version, template_sha):
                path = f'{consumer_api}/pipelines/{pipeline["id"]}'
                expected_jobs = {f'leaf_{version}', f'seed_{version}'}
                jobs = call(path + '/jobs')
                assert len(jobs) == 2 and {job['name'] for job in jobs} == expected_jobs, jobs
                marker = f'{label}-{version}'
                assert run_job(root, env, base, token, consumer['id'], 'main', marker, runner,
                               expected_jobs, trace_marker=marker.encode(), pipeline_source='api')

                def successful():
                    result = call(path)
                    return result if result['status'] == 'success' else None

                result = wait_for(successful, f'Pipeline {pipeline["id"]} did not succeed', timeout=12)
                assert result['sha'] == consumer_sha and result['source'] == 'api', result
                return {'id': result['id'], 'jobs': sorted(expected_jobs), 'template_sha': template_sha,
                        'source': result['source'], 'status': result['status']}

            assert call(consumer_api + '/pipelines?source=api') == []
            current = verify_pipeline(compile_while_moving(create_pipeline), 'old', old)
            following = verify_pipeline(create_pipeline(), 'new', new)
            pipelines = call(consumer_api + '/pipelines?source=api')
            assert len(pipelines) == 2 and {row['id'] for row in pipelines} == {current['id'], following['id']}
            return {'gate': gate_mode, 'current_pipeline': current, 'next_http_pipeline': following}

        def verify(result, sha, version):
            assert result['valid'], result['errors']
            jobs = sorted(job['name'] for job in result['jobs'])
            assert jobs == [f'leaf_{version}', f'seed_{version}'], jobs
            files = {entry['location']: entry for entry in result['includes'] if entry['type'] == 'file'}
            assert files.keys() == {'seed.yml', 'leaf.yml'}, files.keys()
            for name, entry in files.items():
                for link in ('raw', 'blob'):
                    assert urlsplit(entry[link]).path.endswith(f'/-/{link}/{sha}/{name}'), entry
            return {'jobs': jobs, 'include_sha': sha}

        before = call(consumer_api + '/pipelines')
        current = verify(compile_while_moving(lint), old, 'old')
        following = verify(lint(), new, 'new')
        assert call(consumer_api + '/pipelines') == before, 'CI Lint persisted a pipeline'
        return {'gate': gate_mode, 'current_lint': current, 'next_http_lint': following,
                'pipelines_unchanged': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='HTTP URL of disposable stock CE')
    parser.add_argument('--ce-container', help='Existing container for the same stock CE instance')
    parser.add_argument('--runner', type=Path, help='Official GitLab Runner executable for real pipelines')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if bool(args.base) != bool(args.ce_container):
        parser.error('--base and --ce-container must be used together')
    runner = args.runner.resolve(strict=True) if args.runner else None
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN

    with TemporaryDirectory(prefix='ci-moving-include-during-lint-') as directory:
        root, env = Path(directory), os.environ.copy()
        label = 'moving-include-' + uuid4().hex[:10]
        gate, server_env = (None, env) if args.base else forge_gate(root, label, env)
        with server(root, server_env, args.base) as (base, actor, token):
            report = exercise(root, env, base, actor, token, label, args.ce_container, gate, runner)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    if runner:
        print('PASS: moving private include ref stays pinned and both pipelines succeed on GitLab Runner')
    else:
        print('PASS: CI Lint pins the private include ref for one compilation')
