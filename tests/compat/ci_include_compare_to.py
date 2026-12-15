"""Compare explicit rules:changes bases with stock CE and official Runner."""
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

MARKER = b'include-compare-to-runner-verified'


def exercise(root, env, base, actor, token, runner, lint_samples, job_rules=False):
    name = ('job-compare-' if job_rules else 'include-compare-') + uuid4().hex[:8]
    topic = name + '-topic'

    def call(path, method='GET', data=None, expected=200):
        code, result = api(base, token, path, method, data)
        assert code == expected, (method, path, code, expected)
        return result

    project = call('/projects', 'POST', {
        'name': name, 'visibility': 'private', 'default_branch': 'main', 'auto_devops_enabled': False,
    }, 201)
    scope = f"/projects/{project['id']}"
    with ExitStack() as cleanup:
        cleanup.callback(call, scope, 'DELETE', expected=202)
        work = root / 'client'
        smoke.git(env, 'init', '-b', 'main', work)

        def commit(message):
            smoke.git(env, 'add', '.', cwd=work)
            smoke.git(env, '-c', 'user.name=Compare QA', '-c', 'user.email=compare@example.invalid',
                      'commit', '-m', message, cwd=work)
            return git(work, 'rev-parse', 'HEAD')

        (work / 'application.txt').write_text('Initial content\n')
        ancestor = commit('Common ancestor')
        (work / 'base-only.txt').write_text('Changed only in main\n')
        main = commit('Advance the comparison branch [ci skip]')
        smoke.git(env, 'checkout', '-b', topic, ancestor, cwd=work)

        def job():
            return {'tags': [name], 'script': ['echo ' + MARKER.decode()]}

        def included(path, pattern, target, condition=None):
            changes = {'changes': {'paths': [pattern], 'compare_to': target}}
            rule = {'if': condition, **changes} if condition else changes
            return {'local': path, 'rules': [rule]}

        def compared(pattern, target):
            return {'changes': {'paths': [pattern], 'compare_to': target}}

        false_condition = {'if': '$CI_PROJECT_NAME == "disabled"'}
        invalid_comparison = compared('application.txt', 'missing-ref')
        include_config = {
            'include': [
                included('changed.yml', 'application.txt', '$CI_DEFAULT_BRANCH'),
                included('sha.yml', 'application.txt', ancestor),
                included('absent-same.yml', 'application.txt', f'refs/heads/{topic}'),
                included('absent-base-only.yml', 'base-only.txt', 'refs/heads/main'),
                included('absent-disabled.yml', 'application.txt', 'missing-ref', '$CI_PROJECT_NAME == "disabled"'),
            ],
            'root_job': job(),
        }
        job_config = {
            'workflow': {'rules': [
                {'if': '$CI_COMMIT_BRANCH',
                 **compared('application.txt', '$CI_DEFAULT_BRANCH'),
                 'variables': {'QA_COMPARE': 'refs/heads/main'}},
                {'when': 'never'},
            ]},
            'root_job': {**job(), 'rules': [{'when': 'on_success'}, invalid_comparison]},
            'changed_job': {**job(), 'script': ['grep -Fx "Changed only in the topic branch" application.txt'],
                            'rules': [compared('application.txt', '$QA_COMPARE')]},
            'sha_job': {**job(), 'rules': [compared('application.txt', ancestor)]},
            'absent_same_job': {**job(), 'rules': [compared('application.txt', '$CI_COMMIT_SHA')]},
            'absent_base_only_job': {**job(), 'rules': [compared('base-only.txt', 'refs/heads/main')]},
            'absent_disabled_job': {**job(), 'rules': [{**false_condition, **invalid_comparison}]},
        }
        config = job_config if job_rules else include_config
        (work / 'changed.yml').write_text(json.dumps({'changed_job': job()}))
        (work / 'sha.yml').write_text(json.dumps({'sha_job': job()}))
        (work / '.gitlab-ci.yml').write_text(json.dumps(config))
        (work / 'application.txt').write_text('Changed only in the topic branch\n')
        head = commit('Change application and add pipeline [ci skip]')
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  'main:refs/heads/main', f'HEAD:refs/heads/{topic}',
                  cwd=work, credentials=smoke.auth(actor, token))
        for branch, sha in [('main', main), (topic, head)]:
            deadline = time.monotonic() + 25
            while True:
                status, row = api(base, token, scope + '/repository/branches/' + branch)
                if status == 200:
                    assert row['commit']['id'] == sha
                    break
                assert status == 404 and time.monotonic() < deadline
                time.sleep(.25)

        def dry_run(config):
            deadline = time.monotonic() + 25
            while True:
                result = call(scope + '/ci/lint', 'POST', {
                    'content': json.dumps(config), 'ref': f'refs/heads/{topic}',
                    'dry_run': True, 'include_jobs': True,
                })
                if result['errors'] != ['Reference not found'] or time.monotonic() >= deadline:
                    return result
                time.sleep(.5)

        static = call(scope + '/ci/lint?' + urlencode({'content_ref': topic, 'include_jobs': 'true'}))
        jobs = {'root_job', 'changed_job', 'sha_job'}
        dry = dry_run(config)
        for result in (static, dry):
            assert result['valid'] and not result['errors'], result['errors']
        static_jobs = {key for key in job_config if key != 'workflow'} if job_rules else jobs
        assert {entry['name'] for entry in static['jobs']} == static_jobs, static['jobs']
        assert {entry['name'] for entry in dry['jobs']} == jobs, dry['jobs']
        if job_rules:
            blocked = dry_run({
                'workflow': {'rules': [compared('application.txt', '$CI_COMMIT_SHA')]},
                'root_job': {**job(), 'rules': [invalid_comparison]},
            })
            assert not blocked['valid'] and blocked['errors'] == [
                'The pipeline did not run. Review the workflow:rules configuration for the pipeline.'
            ], blocked['errors']
            malformed_job = {**job(), 'rules': [{**invalid_comparison, **false_condition}]}
            lone = dry_run({'root_job': malformed_job})
            assert not lone['valid'] and lone['errors'] == [
                'The resulting pipeline would have been empty. Review the rules configuration.'
            ], lone['errors']
            assert {entry['name'] for entry in lone['jobs']} == {'root_job'}
            assert lone['jobs'][0]['allow_failure'] and lone['jobs'][0]['when'] == 'on_success'
            errors = [dry_run({'root_job': malformed_job, 'fallback': job()})]
            assert errors[0]['errors'] == [
                'Failed to parse rule for root_job: rules:changes:compare_to is not a valid ref'
            ], errors[0]['errors']
            workflow_error = dry_run({
                'workflow': {'rules': [{**invalid_comparison, **false_condition}]},
                'root_job': job(),
            })
            assert not workflow_error['valid'] and workflow_error['errors'] == blocked['errors']
        else:
            invalid_include = included('changed.yml', 'application.txt', 'missing-ref')
            errors = [dry_run({'include': [invalid_include], 'root_job': job()})]
            invalid_include['rules'][0].update(false_condition)
            errors.append(dry_run({'include': [invalid_include], 'root_job': job()}))
        for result in errors:
            assert not result['valid'] and any('compare_to is not a valid ref' in message
                                               for message in result['errors']), result['errors']
        pipeline = call(scope + '/pipeline', 'POST', {'ref': f'refs/heads/{topic}'}, 201)
        assert pipeline['sha'] == head and pipeline['source'] == 'api'
        assert run_job(root, env, base, token, project['id'], topic, name, runner, jobs,
                       trace_marker=None if job_rules else MARKER, pipeline_source='api')
        executed = call(scope + f"/pipelines/{pipeline['id']}/jobs")
        assert len(executed) == 3 and all(row['status'] == 'success' for row in executed)
        checks = {
            **({
                'static_lint_lists_all_jobs_dry_run_selects_matching_jobs': True,
                'workflow_rule_variables_participate_in_job_comparison': True,
                'workflow_filters_pipeline_before_job_ref_resolution': True,
                'first_matching_rule_skips_later_ref_resolution': True,
            } if job_rules else {'static_and_dry_run_lint_select_matching_includes': True}),
            'branch_variable_and_immutable_sha_select_comparison_base': True,
            'same_tip_and_base_side_only_changes_do_not_include_files': True,
            'invalid_ref_error_depends_on_original_clause_order': True,
            'official_runner_successful_api_pipeline_jobs': 3,
        }
        if lint_samples:
            samples = []
            for _ in range(3 + lint_samples):
                started = time.perf_counter_ns()
                result = dry_run(config)
                samples.append((time.perf_counter_ns() - started) / 1e6)
                assert result['valid'] and {entry['name'] for entry in result['jobs']} == jobs
            timings = sorted(samples[3:])
            checks['lint_latency'] = {
                'samples': lint_samples, 'warmups': 3,
                'p50_ms': round(median(timings), 2),
                'p95_ms': round(timings[math.ceil(lint_samples * .95) - 1], 2),
            }
        if job_rules:
            failed_branch = topic + '-invalid'
            split_stage = {'root_job': malformed_job, 'fallback': {**job(), 'stage': 'build'}}
            result = dry_run(split_stage)
            assert result['valid'] and {row['name'] for row in result['jobs']} == {'root_job', 'fallback'}
            waits_for_invalid = dry_run({**split_stage, 'fallback': {
                **job(), 'stage': 'deploy', 'needs': ['root_job'],
            }})
            assert not waits_for_invalid['valid'] and waits_for_invalid['errors'] == [
                "'fallback' job needs 'root_job' job, but the rules for 'root_job' could not be evaluated: "
                'rules:changes:compare_to is not a valid ref'
            ], waits_for_invalid['errors']
            optional = dry_run({**split_stage, 'fallback': {
                **job(), 'stage': 'deploy', 'needs': [{'job': 'root_job', 'optional': True}],
            }})
            assert optional['valid'] and {row['name'] for row in optional['jobs']} == {'root_job', 'fallback'}
            smoke.git(env, 'checkout', '-b', failed_branch, head, cwd=work)
            (work / '.gitlab-ci.yml').write_text(json.dumps(split_stage))
            failure_sha = commit('Exercise an invalid comparison in a separate stage [ci skip]')
            smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                      f'HEAD:refs/heads/{failed_branch}', cwd=work, credentials=smoke.auth(actor, token))
            deadline = time.monotonic() + 25
            while True:
                code, created = api(base, token, scope + '/pipeline', 'POST', {
                    'ref': f'refs/heads/{failed_branch}',
                })
                if code == 201:
                    assert created['sha'] == failure_sha
                    break
                assert code in (400, 404) and time.monotonic() < deadline, code
                time.sleep(.5)
            response_path = scope + f"/pipelines/{created['id']}/jobs"
            failed, = (row for row in call(response_path) if row['name'] == 'root_job')
            assert failed['status'] == 'failed' and failed['allow_failure']
            assert failed['failure_reason'] == 'rules_parse_failure'
            assert failed['runner'] is None
            status, _ = api(base, token, scope + f"/jobs/{failed['id']}/retry", 'POST')
            assert status == 403, status
            assert run_job(root, env, base, token, project['id'], failed_branch, name, runner, {'fallback'},
                           trace_marker=None, pipeline_source='api')
            checks['invalid_ref_is_a_nonretryable_failed_job_in_an_otherwise_empty_stage'] = True
            checks['invalid_rule_blocks_required_need_but_allows_optional_need_in_lint'] = True
        return checks


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE, with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', required=True, type=Path)
    parser.add_argument('--runner', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--lint-samples', type=int, default=0,
                        help='Collect warm serial dry-run CI Lint latency samples')
    parser.add_argument('--job-rules', action='store_true', help='Test job and workflow rules')
    args = parser.parse_args()
    if not 0 <= args.lint_samples <= 50:
        parser.error('lint samples must be between 0 and 50')
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-include-compare-') as (root, env, base, actor, token):
        report = exercise(root, env, base, actor, token, args.runner.resolve(),
                          args.lint_samples, args.job_rules)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: rules:changes compare_to and official Runner')
