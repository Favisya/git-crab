"""Exercise changes and exists regexps with stock CE, Forge and official Runner."""
import argparse
from contextlib import ExitStack
import json
import math
import os
from pathlib import Path
from statistics import median
import tempfile
import time
from urllib.parse import urlencode
from uuid import uuid4

from ci_rules import run_job
from run import PIN, api, git, server, smoke


def exercise(args, root, env, base, owner, token):
    label = 'path-regexp-' + uuid4().hex[:8]
    topic = label + '-topic'

    def call(path, method='GET', payload=None, expected=200):
        status, body = api(base, token, path, method, payload)
        assert status == expected, (method, path, status, expected)
        return body

    with ExitStack() as cleanup:
        def project(suffix):
            row = call('/projects', 'POST', {
                'name': label + suffix, 'visibility': 'private',
                'default_branch': 'main', 'auto_devops_enabled': False,
            }, 201)
            cleanup.callback(call, f"/projects/{row['id']}", 'DELETE', expected=202)
            return row

        def publish(work, entry, branch, message, skip=True):
            smoke.git(env, 'add', '-A', cwd=work)
            smoke.git(env, '-c', 'user.name=CI Regexp QA', '-c', 'user.email=qa@example.invalid',
                      'commit', '-m', message + (' [ci skip]' if skip else ''), cwd=work)
            sha = git(work, 'rev-parse', 'HEAD')
            smoke.git(env, 'push', base + '/' + entry['path_with_namespace'] + '.git',
                      f'HEAD:refs/heads/{branch}', cwd=work, credentials=smoke.auth(owner, token))
            path = f"/projects/{entry['id']}/repository/branches/{branch}"
            deadline = time.monotonic() + 25
            while True:
                code, observed = api(base, token, path)
                if code == 200 and observed['commit']['id'] == sha:
                    return sha
                assert time.monotonic() < deadline, 'new fixture ref not visible'
                time.sleep(.25)

        def put(work, path, content):
            destination = work / path
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_text(content)

        library = project('-library')
        lib = root / 'library'
        smoke.git(env, 'init', '-b', 'main', lib)
        put(lib, 'lib/nested/marker.yaml', 'proof: true\n')
        pinned = publish(lib, library, 'main', 'Pin the external marker')
        (lib / 'lib/nested/marker.yaml').unlink()
        put(lib, 'lib/nested/marker.txt', 'Current fixture does not match\n')
        assert publish(lib, library, 'main', 'Move the library branch') != pinned

        consumer = project('-consumer')
        scope = f"/projects/{consumer['id']}"
        work = root / 'consumer'
        smoke.git(env, 'init', '-b', 'main', work)
        put(work, 'consumer.txt', 'Runner checked out the consumer project\n')
        put(work, 'docs/guide.rb', 'Base content\n')
        publish(work, consumer, 'main', 'Create the comparison base')
        smoke.git(env, 'checkout', '-b', topic, cwd=work)
        put(work, 'src/été.rb', 'Changed Unicode filename on the topic branch\n')
        put(work, 'docs/guide.rb', 'Also change a file excluded by the lookahead\n')
        put(work, 'multiline\nline-anchor.txt', 'Valid Git filename containing a newline\n')
        job = {'tags': [label], 'script': ['test -f consumer.txt']}

        def changes(pattern, compare=None):
            return {'changes': {'regexp': pattern} | ({'compare_to': compare} if compare else {})}

        def exists(pattern, **location):
            return {'exists': {'regexp': pattern, **location}}

        config = {
            'include': [
                {'local': 'from-diff.yml', 'rules': [
                    changes(r'\A(?!docs/).*\.rb\z', '$CI_DEFAULT_BRANCH'),
                ]},
                {'local': 'from-library.yml', 'rules': [
                    exists(r'\Alib/nested/.*\.yaml\z', project=library['path_with_namespace'], ref=pinned),
                ]},
                {'local': 'excluded.yml', 'rules': [
                    exists(r'\Alib/nested/.*\.yaml\z', project=library['path_with_namespace'], ref='main'),
                ]},
            ],
            'workflow': {'rules': [
                {**changes(r'\Asrc/.*\.rb\z', '$CI_DEFAULT_BRANCH'), 'variables': {'QA_SOURCE': 'src'}},
                {'when': 'never'},
            ]},
            'root_job': job,
            'changed_job': {**job, 'rules': [
                changes(r'\A$QA_SOURCE/(?<=src/)[^/]+\.rb\z', '$CI_DEFAULT_BRANCH'),
            ]},
            'present_job': {**job, 'rules': [exists(r'\A(?!docs/)src/.*\.rb\z')]},
            'line_anchor_job': {**job, 'rules': [exists(r'^line-anchor\.txt$')]},
            'whole_path_miss': {**job, 'rules': [exists(r'\Aline-anchor\.txt\z')]},
            'directory_miss': {**job, 'rules': [exists(r'\Asrc\z')]},
            'same_commit_miss': {**job, 'rules': [changes(r'\A.*\.rb\z', '$CI_COMMIT_SHA')]},
            'new_push_only': {**job, 'rules': [
                {'if': '$CI_PIPELINE_SOURCE == "push"', **changes(r'\Adocs/guide\.rb\z')},
            ]},
            'unchanged_push_miss': {**job, 'rules': [
                {'if': '$CI_PIPELINE_SOURCE == "push"', **changes(r'\Asrc/.*\.rb\z')},
            ]},
        }
        put(work, 'from-diff.yml', json.dumps({'include_changes_job': job}))
        put(work, 'from-library.yml', json.dumps({'include_exists_job': job}))
        put(work, '.gitlab-ci.yml', json.dumps(config))
        head = publish(work, consumer, topic, 'Configure regexp-based CI')

        def lint(document, simulate=True):
            payload = {'content': json.dumps(document), 'include_jobs': True,
                       'ref': f'refs/heads/{topic}', 'dry_run': simulate}
            deadline = time.monotonic() + 25
            while True:
                body = call(scope + '/ci/lint', 'POST', payload)
                if body['errors'] != ['Reference not found'] or time.monotonic() >= deadline:
                    return body
                time.sleep(.25)

        # A dry run has no push diff, so the changes clause without compare_to passes.
        expected = {'root_job', 'include_changes_job', 'include_exists_job',
                    'changed_job', 'present_job', 'line_anchor_job'}
        simulated = expected | {'new_push_only', 'unchanged_push_miss'}
        static = call(scope + '/ci/lint?' + urlencode({'content_ref': topic, 'include_jobs': 'true'}))
        assert static['valid'], static['errors']
        assert {row['name'] for row in static['jobs']} == simulated | {
            'whole_path_miss', 'directory_miss', 'same_commit_miss',
        }
        dry = lint(config)
        assert dry['valid'], dry['errors']
        assert {row['name'] for row in dry['jobs']} == simulated, dry['jobs']

        for declaration in (
            {'changes': {'paths': ['src/*'], 'regexp': 'src/'}},
            {'exists': {'paths': ['src/*'], 'regexp': 'src/'}},
            exists('['),
            exists('x' * 256),
            exists(r'x{1001}'),
        ):
            invalid = lint({'root_job': job, 'bad_job': {**job, 'rules': [declaration]}}, False)
            assert not invalid['valid'] and invalid['errors'], declaration
        bad_include = lint({
            'include': [{'local': 'excluded.yml', 'rules': [
                {'if': '$CI_PROJECT_NAME == "never-matches"', **exists('[')},
            ]}],
            'root_job': job,
        }, False)
        assert not bad_include['valid'] and bad_include['errors']
        expanded = lint({
            'variables': {'QA_PATH_PATTERN': 'x' * 256},
            'root_job': job,
            'bad_job': {**job, 'rules': [exists('$QA_PATH_PATTERN')]},
        })
        assert not expanded['valid'] and any(
            'maximum is 255 characters after variable expansion' in error for error in expanded['errors']
        ), expanded['errors']

        pipeline = call(scope + '/pipeline', 'POST', {'ref': f'refs/heads/{topic}'}, 201)
        assert pipeline['sha'] == head
        assert run_job(root, env, base, token, consumer['id'], topic, label, args.runner, expected,
                       trace_marker=None, pipeline_source='api')
        rows = call(scope + f"/pipelines/{pipeline['id']}/jobs")
        assert {row['name'] for row in rows} == expected and all(row['status'] == 'success' for row in rows)

        put(work, 'docs/guide.rb', 'This push changes the documentation file only\n')
        pushed = publish(work, consumer, topic, 'Evaluate changes without compare_to', skip=False)
        query = urlencode({'ref': topic, 'sha': pushed, 'source': 'push'})
        deadline = time.monotonic() + 25
        while not (pipelines := call(scope + '/pipelines?' + query)):
            assert time.monotonic() < deadline, 'expected a push pipeline'
            time.sleep(.25)
        push_jobs = call(scope + f"/pipelines/{pipelines[0]['id']}/jobs")
        assert {row['name'] for row in push_jobs} == expected | {'new_push_only'}

        report = {
            'lookahead_lookbehind_unicode_and_line_anchors': True,
            'whole_path_anchors_distinguish_filenames_that_contain_newlines': True,
            'exists_regexp_excludes_directories_and_matches_a_pinned_external_repository': True,
            'changes_regexp_uses_comparison_and_push_diffs': True,
            'workflow_variables_are_available_to_job_regexp': True,
            'static_validation_rejects_mixed_malformed_large_and_oversized_rules': True,
            'invalid_include_regexp_is_rejected_even_when_if_would_skip_it': True,
            'expanded_length_limit_is_reported': True,
            'official_runner_successful_api_pipeline_jobs': sorted(expected),
        }
        if args.lint_samples:
            # Both targets have the same fixture tree and the same comparison base.
            samples = []
            for _ in range(3 + args.lint_samples):
                started = time.perf_counter_ns()
                result = lint(config)
                samples.append((time.perf_counter_ns() - started) / 1e6)
                assert result['valid'] and {row['name'] for row in result['jobs']} == simulated
            timings = sorted(samples[3:])
            report['lint_latency'] = {
                'samples': args.lint_samples, 'warmups': 3,
                'p50_ms': round(median(timings), 2),
                'p95_ms': round(timings[math.ceil(args.lint_samples * .95) - 1], 2),
            }
        return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--lint-samples', default=0, type=int)
    options = parser.parse_args()
    if not 0 <= options.lint_samples <= 50:
        parser.error('lint samples must be between 0 and 50')
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    options.runner = options.runner.resolve()
    with tempfile.TemporaryDirectory(prefix='ci-path-regexp-') as work:
        root, env = Path(work), os.environ.copy()
        with server(root, env, options.base) as (base, owner, token):
            report = exercise(options, root, env, base, owner, token)
    options.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: rules:changes and rules:exists regexps, official Runner and push')
