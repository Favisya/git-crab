"""Compare conditional CI includes with stock GitLab CE and official Runner."""
import argparse
from contextlib import ExitStack
import json
import math
from pathlib import Path
from statistics import median
import time
from urllib.parse import urlencode
from uuid import uuid4

from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

MARKER = b'conditional-include-runner-verified'


def exercise(root, env, base, actor, token, runner, lint_samples):
    label = 'include-rules-' + uuid4().hex[:8]
    hit, miss, blocked = (label + '-' + suffix for suffix in ('hit', 'miss', 'blocked'))

    def call(path, method='GET', data=None, expected=200):
        status, body = api(base, token, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    def project(suffix, cleanup):
        entry = call('/projects', 'POST', {
            'name': label + suffix, 'visibility': 'private', 'initialize_with_readme': True,
            'default_branch': 'main', 'auto_devops_enabled': False,
        }, 201)
        scope = f"/projects/{entry['id']}"
        cleanup.callback(call, scope, 'DELETE', expected=202)
        return entry, scope

    def commit(repo, message):
        smoke.git(env, 'add', '.', cwd=repo)
        smoke.git(env, '-c', 'user.name=Include Rules QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', message, cwd=repo)
        return git(repo, 'rev-parse', 'HEAD')

    def push(repo, entry, *refs):
        remote = base + '/' + entry['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, *(f'HEAD:refs/heads/{ref}' for ref in refs),
                  credentials=smoke.auth(actor, token), cwd=repo)

    def put(repo, path, value):
        file = repo / path
        file.parent.mkdir(exist_ok=True, parents=True)
        file.write_text(value)

    def job(name):
        return f'{name}:\n  script: echo {MARKER.decode()}\n'

    with ExitStack() as cleanup:
        library, _ = project('-library', cleanup)
        consumer, scope = project('-consumer', cleanup)
        call(scope, 'PUT', {'ci_pipeline_variables_minimum_override_role': 'developer'})
        call(scope + '/variables', 'POST', {'key': 'QA_INCLUDE_PROJECT', 'value': 'enabled',
                                           'masked': False, 'raw': True}, 201)

        lib = root / 'templates'
        smoke.git(env, 'init', '-b', label, lib)
        put(lib, 'proof/template-marker', 'Project that owns this YAML\n')
        put(lib, 'template.yml', """
include:
  - local: nested.yml
    rules:
      - if: '$QA_INCLUDE_PROJECT == "enabled"'
        exists:
          paths: ['proof/template-marker']
  - local: must-not-search-consumer.yml
    rules:
      - exists: ['proof/consumer-marker']
""")
        put(lib, 'nested.yml', job('nested_job'))
        pinned = commit(lib, 'Private CI include library')
        push(lib, library, label)

        work = root / 'consumer'
        smoke.git(env, 'init', '-b', label, work)
        put(work, 'proof/consumer-marker', 'Project that starts the pipeline\n')
        put(work, 'app/code.txt', 'seed\n')
        initial = commit(work, 'Base without CI')
        push(work, consumer, hit, miss, blocked)
        config = f"""
default:
  tags: [{label}]
include:
  - local: 'ci/push.yml'
    rules:
      - if: '$CI_PIPELINE_SOURCE == "push" && $QA_INCLUDE_PROJECT == "enabled"'
        exists: ['proof/consumer-marker']
        when: always
  - local: 'ci/api.yml'
    rules:
      - if: '$CI_PIPELINE_SOURCE == "api" && $QA_INCLUDE_PROJECT == "override"'
  - local: 'ci/change.yml'
    rules:
      - if: '$CI_PIPELINE_SOURCE == "push"'
        changes: ['app/**/*.txt']
  - local: 'absent-first-match.yml'
    rules:
      - when: never
      - when: always
  - project: 'not-a-permitted-project/never-requested'
    file: '/absent.yml'
    rules:
      - if: '$CI_COMMIT_BRANCH == "never-requested"'
  - project: '{library["path_with_namespace"]}'
    ref: '{pinned}'
    file: '/template.yml'
  - local: 'ci/noop.yml'
{job('root_job')}
"""
        put(work, '.gitlab-ci.yml', config)
        put(work, 'ci/push.yml', job('push_job'))
        put(work, 'ci/api.yml', job('api_job'))
        put(work, 'ci/change.yml', job('changed_job'))
        put(work, 'ci/noop.yml', 'include: [{ local: absent.yml, rules: [{ when: never }] }]\n')
        put(work, 'app/code.txt', 'changed\n')
        hit_sha = commit(work, 'Install pipeline and change selected path')
        push(work, consumer, hit)

        def pipelines(ref, source):
            return call(scope + '/pipelines?' + urlencode({'ref': ref, 'source': source}))

        def run_pipeline(ref, source, sha, expected):
            pipeline = None
            deadline = time.monotonic() + 35
            while time.monotonic() < deadline:
                rows = pipelines(ref, source)
                if rows:
                    pipeline, = rows
                    if pipeline['status'] == 'pending':
                        break
                    assert pipeline['status'] != 'failed', pipeline['status']
                time.sleep(.25)
            else:
                raise AssertionError(('pending pipeline missing', source, ref, pipeline))
            assert pipeline['sha'] == sha
            jobs = call(scope + f"/pipelines/{pipeline['id']}/jobs")
            assert {item['name'] for item in jobs} == expected, jobs
            assert run_job(root, env, base, token, consumer['id'], ref, label, runner,
                           expected, trace_marker=MARKER, pipeline_source=source)

        hit_jobs = {'root_job', 'nested_job', 'push_job', 'changed_job'}
        run_pipeline(hit, 'push', hit_sha, hit_jobs)
        smoke.git(env, 'reset', '--soft', initial, cwd=work)
        put(work, 'app/code.txt', 'seed\n')
        miss_sha = commit(work, 'Install pipeline without changing selected path')
        push(work, consumer, miss)
        run_pipeline(miss, 'push', miss_sha, hit_jobs - {'changed_job'})
        call(scope + '/pipeline', 'POST', {'ref': hit, 'variables': [
            {'key': 'QA_INCLUDE_PROJECT', 'value': 'override', 'variable_type': 'env_var'},
        ]}, 201)
        run_pipeline(hit, 'api', hit_sha, {'root_job', 'api_job'})

        def lint(text, reference):
            return call(scope + '/ci/lint', 'POST', {
                'content': text, 'ref': reference, 'dry_run': True, 'include_jobs': True,
            })

        report = lint(config, hit)
        assert report['valid'], report['errors']
        assert {entry['name'] for entry in report['jobs']} == hit_jobs
        sources = {entry['location'].lstrip('/'): entry for entry in report['includes']}
        assert sources['nested.yml']['context_project'] == library['path_with_namespace']
        assert sources['nested.yml']['context_sha'] == pinned
        assert 'ci/api.yml' not in sources and 'absent-first-match.yml' not in sources
        invalid = lint("include: [{local: missing.yml, rules: [{when: manual}]}]\n" + job('local'), hit)
        assert not invalid['valid'] and invalid['errors'] and not invalid['jobs']

        refused = 'include: [{ local: absent.yml, rules: [{when: never}] }]\n'
        put(work, '.gitlab-ci.yml', refused)
        blocked_sha = commit(work, 'Push configuration with every include disabled')
        push(work, consumer, blocked)
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            branch = call(scope + '/repository/branches/' + blocked)
            if branch['commit']['id'] == blocked_sha:
                empty = lint(refused, blocked)
                if empty['errors'] not in (['Reference not found'], ['Commit not found']):
                    break
            time.sleep(.25)
        else:
            raise AssertionError('new blocked-branch revision did not become visible to CI Lint')
        assert not empty['valid'] and not empty['jobs'] and any(
            'resulting pipeline would have been empty' in message for message in empty['errors']
        ), empty
        call(scope + '/pipeline', 'POST', {'ref': blocked}, 400)
        assert not pipelines(blocked, 'api')
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            assert not pipelines(blocked, 'push')
            time.sleep(.25)

        checks = {
            'first_matching_rule_filters_before_fetch': True,
            'exists_uses_the_containing_repository_and_pinned_commit': True,
            'changes_compares_the_previous_git_push': True,
            'pipeline_source_and_project_variables_select_files': True,
            'api_overrides_take_precedence_over_project_variables': True,
            'nested_fully_filtered_file_is_a_noop': True,
            'all_filtered_creates_no_pipeline_and_lint_reports_empty': True,
            'lint_reports_selected_sources_and_rejects_invalid_when': True,
            'official_runner_jobs': {'push_with_changes': 4, 'push_without_changes': 3, 'api': 2},
        }
        if lint_samples:
            for _ in range(3):
                assert lint(config, hit)['valid']
            timings = []
            for _ in range(lint_samples):
                before = time.perf_counter_ns()
                result = lint(config, hit)
                timings.append((time.perf_counter_ns() - before) / 1e6)
                assert result['valid'] and {entry['name'] for entry in result['jobs']} == hit_jobs
            timings.sort()
            checks['lint_latency'] = {
                'samples': lint_samples, 'warmups': 3,
                'p50_ms': round(median(timings), 2),
                'p95_ms': round(timings[math.ceil(len(timings) * .95) - 1], 2),
            }
        return checks


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable CE using QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--lint-samples', type=int, default=0,
                        help='Collect serial warm CI Lint latency samples after the runner checks')
    args = parser.parse_args()
    if not 0 <= args.lint_samples <= 50:
        parser.error('lint samples must be between 0 and 50')
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-include-rules-') as (root, env, base, actor, token):
        result = exercise(root, env, base, actor, token, args.runner.resolve(), args.lint_samples)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
    print('PASS: conditional GitLab includes, lint, and official Runner')
