"""Compare cross-project rules:exists with packaged CE and an official Runner."""
import argparse
from contextlib import ExitStack
import json
import math
import os
from pathlib import Path
from statistics import median
import tempfile
import time
from uuid import uuid4

from ci_rules import run_job
from run import PIN, api, git, server, smoke


def exercise(args, root, env, base, owner, token):
    label = 'exists-project-' + uuid4().hex[:8]
    topic = label + '-topic'

    def call(path, method='GET', payload=None, expected=200, auth=token):
        status, body = api(base, auth, path, method, payload)
        assert status == expected, (method, path, status, expected)
        return body

    with ExitStack() as cleanup:
        def project(suffix):
            entry = call('/projects', 'POST', {
                'name': label + suffix, 'visibility': 'private',
                'default_branch': 'main', 'auto_devops_enabled': False,
            }, 201)
            scope = f"/projects/{entry['id']}"
            cleanup.callback(call, scope, 'DELETE', expected=202)
            return entry, scope

        library, library_api = project('-library')
        consumer, scope = project('-consumer')
        library_path = library['path_with_namespace']
        if args.base:
            peer_token = env['QA_PEER_TOKEN']
        else:
            peer_token = smoke.run(smoke.BINARY, 'create-user', 'exists-peer', env=env).stdout.decode().strip()
        peer_id = call('/user', auth=peer_token)['id']

        def publish(work, entry, message, branch='main'):
            smoke.git(env, 'add', '-A', cwd=work)
            smoke.git(env, '-c', 'user.name=Existence Rules QA', '-c',
                      'user.email=qa@example.invalid', 'commit', '-m', message + ' [ci skip]', cwd=work)
            sha = git(work, 'rev-parse', 'HEAD')
            remote = base + '/' + entry['path_with_namespace'] + '.git'
            refs = ['HEAD:refs/heads/main']
            if branch != 'main':
                refs.append(f'HEAD:refs/heads/{branch}')
            smoke.git(env, 'push', remote, *refs, cwd=work,
                      credentials=smoke.auth(owner, token))
            branch_api = f"/projects/{entry['id']}/repository/branches/{branch}"
            deadline = time.monotonic() + 25
            while True:
                code, observed = api(base, token, branch_api)
                if code == 200 and observed['commit']['id'] == sha:
                    return sha
                assert time.monotonic() < deadline, 'new fixture ref not visible'
                time.sleep(.25)

        lib = root / 'library'
        smoke.git(env, 'init', '-b', 'main', lib)
        (lib / 'proof').mkdir()
        (lib / 'proof' / 'pinned.txt').write_text('File present only at the pinned commit\n')
        pinned = publish(lib, library, 'Add pinned marker')
        (lib / 'proof' / 'pinned.txt').unlink()
        (lib / 'proof' / 'current.txt').write_text('File on the current default branch\n')
        assert publish(lib, library, 'Move the library branch') != pinned

        def exists(marker, reference=None, path=library_path):
            fields = {'paths': [marker], 'project': path}
            if reference is not None:
                fields['ref'] = reference
            return {'exists': fields}

        job = {'tags': [label], 'script': ['test -f consumer.txt']}
        config = {
            'include': [
                {'local': 'pinned.yml', 'rules': [exists('proof/pinned.txt', pinned)]},
                {'local': 'default.yml', 'rules': [exists('proof/current.txt')]},
                {'local': 'not-present.yml', 'rules': [exists('proof/pinned.txt', 'refs/heads/main')]},
                {'local': 'skip-before-error.yml', 'rules': [
                    {'if': '$CI_PROJECT_NAME == "never-matches"', **exists('proof/current.txt', 'missing-ref')},
                ]},
            ],
            'workflow': {'rules': [
                {**exists('proof/pinned.txt', pinned), 'variables': {'QA_LIBRARY_SHA': pinned}},
                {'when': 'never'},
            ]},
            'root_job': job,
            'external_job': {**job, 'variables': {'QA_LIBRARY_PATH': library_path}, 'rules': [
                exists('proof/pinned.txt', '$QA_LIBRARY_SHA', '$QA_LIBRARY_PATH'),
            ]},
            'absent_job': {**job, 'rules': [exists('proof/pinned.txt', 'main')]},
        }
        work = root / 'consumer'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / 'consumer.txt').write_text('Runner checks out the consumer repository\n')
        (work / 'pinned.yml').write_text(json.dumps({'pinned_job': job}))
        (work / 'default.yml').write_text(json.dumps({'default_job': job}))
        (work / '.gitlab-ci.yml').write_text(json.dumps(config))
        consumer_sha = publish(work, consumer, 'Use explicit project and ref rules', topic)
        assert not call(scope + '/repository/branches/' + topic)['protected']

        def lint(document, auth=token, simulate=True):
            payload = {'content': json.dumps(document), 'include_jobs': True, 'ref': f'refs/heads/{topic}',
                       'dry_run': simulate}
            deadline = time.monotonic() + 25
            while True:
                body = call(scope + '/ci/lint', 'POST', payload, auth=auth)
                if body['errors'] != ['Reference not found'] or time.monotonic() >= deadline:
                    return body
                time.sleep(.25)

        expected = {'root_job', 'external_job', 'pinned_job', 'default_job'}
        static = lint(config, simulate=False)
        assert static['valid'] and {row['name'] for row in static['jobs']} == expected | {'absent_job'}
        result = lint(config)
        assert result['valid'] and {row['name'] for row in result['jobs']} == expected, result['errors']
        missing_ref = exists('proof/pinned.txt', 'missing-ref')
        errors = {
            'include': lint({
                'include': [{'local': 'pinned.yml', 'rules': [
                    {**missing_ref, 'if': '$CI_PROJECT_NAME == "never-matches"'},
                ]}],
                'root_job': job,
            }),
            'job': lint({'root_job': job, 'bad_job': {**job, 'rules': [missing_ref]}}),
            'workflow': lint({'workflow': {'rules': [missing_ref]}, 'root_job': job}),
        }
        lookup_error = f"rules:exists:ref `missing-ref` is not a valid ref in project `{library_path}`"
        assert not errors['include']['valid'] and any(lookup_error in error for error in errors['include']['errors'])
        assert not errors['job']['valid'] and errors['job']['errors'] == [
            f'Failed to parse rule for bad_job: {lookup_error}',
        ], errors['job']['errors']
        assert not errors['workflow']['valid'] and any(
            'Review the workflow:rules' in error for error in errors['workflow']['errors']
        ), errors['workflow']['errors']
        invalid_shape = lint({'root_job': {**job, 'rules': [
            {'exists': {'paths': ['proof/pinned.txt'], 'ref': pinned}},
        ]}}, simulate=False)
        assert not invalid_shape['valid'], invalid_shape['errors']

        call(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 30}, 201)
        diagnostic = f'rules:exists:project `{library_path}` not found or access denied'
        outsiders = lint(config, auth=peer_token)
        assert not outsiders['valid'] and any(diagnostic in error for error in outsiders['errors']), outsiders['errors']
        denied_workflow = lint({'workflow': config['workflow'], 'root_job': job}, auth=peer_token)
        assert not denied_workflow['valid'] and denied_workflow['errors'] == errors['workflow']['errors']
        denied_job = lint({'root_job': job, 'external_job': {**job, 'rules': [
            exists('proof/pinned.txt', pinned),
        ]}}, auth=peer_token)
        assert not denied_job['valid'] and denied_job['errors'] == [
            f'Failed to parse rule for external_job: {diagnostic}',
        ], denied_job['errors']
        member = f'{library_api}/members/{peer_id}'
        guest_status, _ = api(base, token, library_api + '/members', 'POST', {
            'user_id': peer_id, 'access_level': 10,
        })
        if args.base:
            assert guest_status == 201
            guest = lint(config, auth=peer_token)
            assert not guest['valid'] and any(diagnostic in error for error in guest['errors']), guest['errors']
            call(member, 'PUT', {'access_level': 20})
        else:
            assert guest_status == 400, guest_status
            call(library_api + '/members', 'POST', {'user_id': peer_id, 'access_level': 20}, 201)
        reporter = lint(config, auth=peer_token)
        assert reporter['valid'] and {row['name'] for row in reporter['jobs']} == expected, reporter['errors']
        call(member, 'DELETE', expected=204)
        revoked = lint(config, auth=peer_token)
        assert not revoked['valid'] and any(diagnostic in error for error in revoked['errors']), revoked['errors']
        call(scope + '/pipeline', 'POST', {'ref': f'refs/heads/{topic}'}, 400, auth=peer_token)

        secret = 'fixture-' + uuid4().hex
        call(scope + '/variables', 'POST', {'key': 'QA_PRIVATE_REF', 'value': secret, 'masked': True}, 201)
        masked = lint({'root_job': job, 'bad_job': {**job, 'rules': [
            exists('proof/pinned.txt', 'missing/$QA_PRIVATE_REF'),
        ]}})
        assert not masked['valid'] and any('rules:exists:ref' in error for error in masked['errors'])
        assert all(secret not in error for error in masked['errors'])

        pipeline = call(scope + '/pipeline', 'POST', {'ref': f'refs/heads/{topic}'}, 201)
        assert pipeline['sha'] == consumer_sha
        assert run_job(root, env, base, token, consumer['id'], topic, label, args.runner, expected,
                       trace_marker=None, pipeline_source='api')
        actual = call(scope + f"/pipelines/{pipeline['id']}/jobs")
        assert {row['name'] for row in actual} == expected and all(row['status'] == 'success' for row in actual)

        report = {
            'pinned_and_default_refs_read_the_library_tree': True,
            'static_lint_lists_jobs_before_workflow_and_job_evaluation': True,
            'workflow_variable_project_and_ref_choose_jobs': True,
            'missing_ref_errors_and_original_clause_order': True,
            'explicit_ref_requires_project': True,
            'private_library_denies_outsider_and_revoked_reporter': True,
            'include_workflow_and_job_rules_check_actor_access_independently': True,
            'private_library_reachable_by_reporter': True,
            'direct_guest_membership_http_status': guest_status,
            'direct_guest_cannot_read_the_library_on_ce': True if args.base else None,
            'invalid_ref_diagnostics_do_not_reveal_masked_value': True,
            'official_runner_successful_api_pipeline_jobs': sorted(expected),
        }
        if args.lint_samples:
            times = []
            for _ in range(3 + args.lint_samples):
                start = time.perf_counter_ns()
                result = lint(config)
                times.append((time.perf_counter_ns() - start) / 1e6)
                assert result['valid'] and {row['name'] for row in result['jobs']} == expected
            timings = sorted(times[3:])
            report['lint_latency'] = {
                'samples': args.lint_samples, 'warmups': 3,
                'p50_ms': round(median(timings), 2),
                'p95_ms': round(timings[math.ceil(args.lint_samples * .95) - 1], 2),
            }
        return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with owner and peer QA credentials')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--lint-samples', type=int, default=0)
    options = parser.parse_args()
    if not 0 <= options.lint_samples <= 50:
        parser.error('lint samples must be between 0 and 50')
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    options.runner = options.runner.resolve()
    with tempfile.TemporaryDirectory(prefix='ci-exists-project-') as work:
        root, env = Path(work), os.environ.copy()
        with server(root, env, options.base) as (base, owner, token):
            report = exercise(options, root, env, base, owner, token)
    options.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: cross-project rules:exists, role checks and official Runner')
