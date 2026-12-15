"""Run pinned component includes on packaged CE and Forge with GitLab Runner."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import shutil
from statistics import median, quantiles
import sys
import tempfile
import time
from urllib.parse import urlsplit
from uuid import uuid4

from ci_rules import run_job
from run import PIN, api, git, server, smoke


def trace_git_refs(root, env):
    directory = root / 'trace-bin'
    directory.mkdir()
    trace = directory / 'resolved-refs'
    trace.touch()
    real_git = shutil.which('git', path=env['PATH'])
    assert real_git
    wrapper = directory / 'git'
    wrapper.write_text(f'''#!{sys.executable}
import os
import sys

args = sys.argv[1:]
if args[:1] == ['--git-dir'] and args[2:6] == ['show-ref', '--verify', '--hash', '--']:
    with open({str(trace)!r}, 'a', encoding='utf-8') as output:
        output.write(args[-1] + '\\n')
os.execv({real_git!r}, [{real_git!r}, *args])
''')
    wrapper.chmod(0o700)
    return trace, env | {'PATH': f"{directory}{os.pathsep}{env['PATH']}"}


def exercise(args, root, env, base, owner, token, trace):
    label = 'component-' + uuid4().hex[:8]
    topic = label + '-topic'

    def call(path, method='GET', payload=None, expected=200, auth=token):
        status, body = api(base, auth, path, method, payload)
        assert status == expected, (method, path, status, expected)
        return body

    with ExitStack() as cleanup:
        def project(suffix):
            entry = call('/projects', 'POST', {'name': label + suffix, 'visibility': 'private',
                                              'default_branch': 'main', 'auto_devops_enabled': False}, 201)
            scope = f"/projects/{entry['id']}"
            cleanup.callback(call, scope, 'DELETE', expected=202)
            return entry, scope

        library, library_api = project('-library')
        consumer, scope = project('-consumer')
        authority = urlsplit(base).netloc
        source = library['path_with_namespace']
        peer_token = env['QA_PEER_TOKEN'] if args.base else smoke.run(
            smoke.BINARY, 'create-user', 'component-peer', env=env).stdout.decode().strip()
        peer_id = call('/user', auth=peer_token)['id']

        def publish(work, entry, message, *refs):
            smoke.git(env, 'add', '-A', cwd=work)
            smoke.git(env, '-c', 'user.name=CI Component QA', '-c',
                      'user.email=qa@example.invalid', 'commit', '-m', message + ' [ci skip]', cwd=work)
            remote = base + '/' + entry['path_with_namespace'] + '.git'
            smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', *refs, cwd=work,
                      credentials=smoke.auth(owner, token))
            return git(work, 'rev-parse', 'HEAD')

        job = {'tags': [label], 'script': ['test -f consumer.txt', 'test ! -d templates']}
        lib = root / 'library'
        smoke.git(env, 'init', '-b', 'main', lib)
        (lib / 'templates' / 'folder').mkdir(parents=True)
        shared_branch = label + '-shared'

        def write_shared_components(version):
            for name in ('first', 'second'):
                (lib / 'templates' / f'{name}.yml').write_text(
                    json.dumps({f'{name}_{version}': job}))

        if args.shared_branch:
            write_shared_components('old')
        spec = 'spec:\n  inputs:\n    job:\n      default: default_component_job\n'
        pinned_job = directory_job = job
        if args.context:
            spec += '  component: [name, sha, reference, version]\n'
            pinned_job = {**job, 'variables': {
                'NAME': '$[[ component.name ]]',
                'HASH': '$[[ component.sha ]]',
                'REFERENCE': '$[[ component.reference ]]',
                'VERSION': '$[[ component.version | default(component.sha) | truncate(0, 8) ]]',
            }, 'script': job['script'] + [
                'test "$NAME" = check', 'test "$HASH" = "$QA_PINNED_SHA"',
                'test "$REFERENCE" = "$QA_PINNED_SHA"', 'test "$VERSION" = "${QA_PINNED_SHA:0:8}"',
            ]}
            directory_job = {**job, 'variables': {
                'VERSION': '$[[ component.version | default(component.reference) ]]',
                'PLAIN': '$[[ component.version | default(\'missing\') ]]',
            }, 'script': job['script'] + ['test "$VERSION" = v1.2.3', 'test "$PLAIN" = missing']}
            (lib / 'templates' / 'hidden.yml').write_text(
                'spec:\n  component: [name]\n---\n' + json.dumps({'hidden': {
                    **job, 'variables': {'HIDDEN': '$[[ component.sha ]]'}}}))
            (lib / 'templates' / 'bad-header.yml').write_text(
                'spec:\n  include: [{local: nested.yml}]\n---\n' + json.dumps({'bad_header': job}))
        (lib / 'templates' / 'check.yml').write_text(
            spec + '---\n' + json.dumps({'include': {'local': 'nested.yml'}, '$[[ inputs.job ]]': pinned_job}))
        directory_spec = 'spec:\n  component: [reference, version]\n---\n' if args.context else ''
        (lib / 'templates' / 'folder' / 'template.yml').write_text(
            directory_spec + json.dumps({'directory_component': directory_job}))
        (lib / 'nested.yml').write_text(json.dumps({'nested_component': job}))
        pinned_refs = ['HEAD:refs/tags/v1.2.3']
        if args.shared_branch:
            pinned_refs.append(f'HEAD:refs/heads/{shared_branch}')
        pinned = publish(lib, library, 'Seed two component file layouts', *pinned_refs)
        if args.released_tag:
            call(library_api + '/releases', 'POST', {
                'tag_name': 'v1.2.3', 'name': 'Pinned release', 'description': 'Keep the original template',
            }, 201)
            (lib / 'templates' / 'folder' / 'template.yml').write_text(json.dumps({'retagged_component': job}))
        (lib / 'templates' / 'check.yml').write_text(json.dumps({'current_component': job}))
        (lib / 'nested.yml').unlink()
        if args.shared_branch:
            write_shared_components('new')
        current = publish(lib, library, 'Move the library main branch',
                          *(['+HEAD:refs/tags/v1.2.3'] if args.released_tag else []))
        assert current != pinned
        if args.released_tag:
            deadline = time.monotonic() + 25
            while call(library_api + '/repository/tags/v1.2.3')['commit']['id'] != current:
                assert time.monotonic() < deadline, 'retagged component ref did not update'
                time.sleep(.25)

        config = {'include': [
            {'component': f'$CI_SERVER_FQDN/{source}/check@{pinned}', 'inputs': {'job': 'pinned_component'}},
            {'component': f'$CI_SERVER_FQDN/{source}/folder@v1.2.3'},
            {'component': f'$CI_SERVER_FQDN/{source}/check@main'},
            {'component': 'does-not-exist.invalid/no/project/component@main', 'rules': [{'when': 'never'}]},
        ], 'root_job': job}
        if args.shared_branch:
            config['include'].extend({'component': f'$CI_SERVER_FQDN/{source}/{name}@{shared_branch}'}
                                     for name in ('first', 'second'))
        if args.location_variables:
            for key, value in {'QA_COMPONENT_PROJECT': source, 'QA_COMPONENT_SHA': pinned}.items():
                call(scope + '/variables', 'POST', {'key': key, 'value': value}, 201)
            config['include'][0]['component'] = '$CI_SERVER_FQDN/${QA_COMPONENT_PROJECT}/check@${QA_COMPONENT_SHA}'
        if args.context:
            config['variables'] = {'QA_PINNED_SHA': pinned}
        work = root / 'consumer'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / 'consumer.txt').write_text('The runner checks out the consumer project.\n')
        (work / '.gitlab-ci.yml').write_text(json.dumps(config))
        consumer_refs = [f'HEAD:refs/heads/{topic}']
        if args.shared_branch:
            consumer_refs.append(f'HEAD:refs/heads/{topic}-updated')
        consumer_sha = publish(work, consumer, 'Use components pinned by SHA, tag and branch', *consumer_refs)

        def lint(document=config, auth=token):
            payload = {'content': json.dumps(document), 'ref': f'refs/heads/{topic}',
                       'include_jobs': True, 'dry_run': True}
            deadline = time.monotonic() + 30
            while True:
                body = call(scope + '/ci/lint', 'POST', payload, auth=auth)
                if body['errors'] != ['Reference not found'] or time.monotonic() >= deadline:
                    return body
                time.sleep(.25)

        def shared_ref_reads():
            if trace:
                return trace.read_text().splitlines().count(f'refs/heads/{shared_branch}')
            return 0

        def assert_one_shared_ref_read(before):
            if trace:
                assert shared_ref_reads() - before == 1, 'shared component ref resolved more than once'

        expected = {'pinned_component', 'nested_component', 'directory_component', 'current_component', 'root_job'}
        old_jobs = expected | {'first_old', 'second_old'} if args.shared_branch else expected
        reads_before = shared_ref_reads()
        result = lint()
        assert_one_shared_ref_read(reads_before)
        assert result['valid'] and {row['name'] for row in result['jobs']} == old_jobs, result['errors']
        metadata = {row['location']: row for row in result['includes'] if row['type'] == 'component'}
        assert len(metadata) == (5 if args.shared_branch else 3), result['includes']
        for name, reference, sha, path in (
                ('check', pinned, pinned, 'templates/check.yml'),
                ('folder', 'v1.2.3', pinned, 'templates/folder/template.yml'),
                ('check', 'main', current, 'templates/check.yml')):
            address = f'{authority}/{source}/{name}@{reference}'
            assert metadata[address] == {
                'type': 'component', 'location': address,
                'blob': f'{base}/{source}/-/blob/{sha}/{path}', 'raw': None, 'extra': {},
                'context_project': consumer['path_with_namespace'], 'context_sha': consumer_sha,
            }, metadata[address]
        nested, = [row for row in result['includes'] if row['location'].lstrip('/') == 'nested.yml']
        assert nested['context_project'] == source and nested['context_sha'] == pinned, nested

        def assert_shared_revision(result, sha):
            by_address = {row['location']: row for row in result['includes'] if row['type'] == 'component'}
            for name in ('first', 'second'):
                address = f'{authority}/{source}/{name}@{shared_branch}'
                assert by_address[address]['blob'] == f'{base}/{source}/-/blob/{sha}/templates/{name}.yml'

        if args.shared_branch:
            assert_shared_revision(result, pinned)

        for address, reason in (
                (f'wrong-host.invalid/{source}/check@main', 'the component path is not supported'),
                (f'{authority}/{source}/check@missing-branch', 'content not found'),
                (f'{authority}/{source}/missing@main', 'content not found'),
                (f'{authority}/{source}/check@~latest', 'The ~latest version reference is not supported for non-catalog resources. Use a tag, branch, or commit SHA instead.'),
                (f'{authority}/{source}/check@1.2', 'The partial semantic version reference is not supported for non-catalog resources. Use a tag, branch, or commit SHA instead.')):
            invalid = lint({'include': {'component': address}, 'root_job': job})
            assert not invalid['valid'] and invalid['errors'] == [f"Component '{address}' - {reason}"], invalid['errors']

        if args.context:
            address = f'{authority}/{source}/hidden@main'
            invalid = lint({'include': {'component': address}, 'root_job': job})
            assert not invalid['valid'] and any(
                'unknown interpolation provided: `sha` in `component.sha`' in error
                for error in invalid['errors']), invalid['errors']
            address = f'{authority}/{source}/bad-header@main'
            invalid = lint({'include': {'component': address}, 'root_job': job})
            assert not invalid['valid'] and any(
                f'Component `{address}` cannot use `spec:include`' in error
                for error in invalid['errors']), invalid['errors']

        call(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 30}, 201)
        denied = lint(auth=peer_token)
        reason = "project does not exist or you don't have sufficient permissions"
        assert not denied['valid'] and any(reason in error for error in denied['errors']), denied['errors']
        call(library_api + '/members', 'POST', {'user_id': peer_id, 'access_level': 20}, 201)
        assert lint(auth=peer_token)['valid']
        call(library_api + f'/members/{peer_id}', 'DELETE', expected=204)
        assert not lint(auth=peer_token)['valid']

        pipeline = call(scope + '/pipeline', 'POST', {'ref': f'refs/heads/{topic}'}, 201)
        assert pipeline['sha'] == consumer_sha
        assert run_job(root, env, base, token, consumer['id'], topic, label, args.runner, old_jobs,
                       trace_marker=None, pipeline_source='api')
        actual = call(scope + f"/pipelines/{pipeline['id']}/jobs")
        assert {row['name'] for row in actual} == old_jobs and all(row['status'] == 'success' for row in actual)

        lint_jobs = old_jobs
        if args.shared_branch:
            remote = f'{base}/{source}.git'
            smoke.git(env, 'push', remote, f'HEAD:refs/heads/{shared_branch}', cwd=lib,
                      credentials=smoke.auth(owner, token))
            deadline = time.monotonic() + 25
            while call(library_api + f'/repository/branches/{shared_branch}')['commit']['id'] != current:
                assert time.monotonic() < deadline, 'updated shared component branch did not become visible'
                time.sleep(.25)
            lint_jobs = expected | {'first_new', 'second_new'}
            reads_before = shared_ref_reads()
            updated = lint()
            assert_one_shared_ref_read(reads_before)
            assert updated['valid'] and {row['name'] for row in updated['jobs']} == lint_jobs, updated['errors']
            assert_shared_revision(updated, current)
            next_topic = topic + '-updated'
            next_pipeline = call(scope + '/pipeline', 'POST', {'ref': f'refs/heads/{next_topic}'}, 201)
            assert next_pipeline['sha'] == consumer_sha
            assert run_job(root, env, base, token, consumer['id'], next_topic, label, args.runner, lint_jobs,
                           trace_marker=None, pipeline_source='api')

        samples = []
        for index in range(3 + args.lint_samples):
            start = time.perf_counter_ns()
            observed = lint()
            elapsed = (time.perf_counter_ns() - start) / 1e6
            assert observed['valid'] and {row['name'] for row in observed['jobs']} == lint_jobs
            if index >= 3:
                samples.append(elapsed)
        report = {'by_sha_tag_and_branch': True, 'flat_and_directory_layout': True,
                  'typed_input_and_pinned_local_include': True, 'lint_metadata_matches_ce': True,
                  'foreign_address_and_missing_content_refusals': True, 'private_library_membership': True,
                  'official_runner_successful_api_pipeline_jobs': sorted(old_jobs)}
        if args.shared_branch:
            report['same_ref_components_follow_a_branch_update_between_requests'] = True
            report['official_runner_successful_api_pipeline_jobs_after_branch_update'] = sorted(lint_jobs)
        if args.context:
            report.update(component_context_and_default_function_reach_the_runner=True,
                          undeclared_context_field_and_spec_include_rejected=True)
        if args.released_tag:
            report['release_commit_survives_a_moved_tag'] = True
        if args.location_variables:
            report['project_variables_resolve_private_component_and_pin_the_revision'] = True
        if samples:
            report['warm_lint_http_ms'] = {'requests': len(samples), 'warmups': 3,
                                          'p50': round(median(samples), 2),
                                          'p95': round(quantiles(samples, n=20, method='inclusive')[18], 2)}
        return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Existing disposable CE with owner and peer credentials')
    for name in ('upstream', 'runner', 'output'):
        parser.add_argument('--' + name, type=Path, required=True)
    parser.add_argument('--lint-samples', type=int, default=20, choices=range(2, 51))
    parser.add_argument('--context', action='store_true', help='Also exercise spec:component and default()')
    parser.add_argument('--released-tag', action='store_true', help='Move a fixture tag after creating its release')
    parser.add_argument('--location-variables', action='store_true', help='Use project variables in the private component address')
    parser.add_argument('--shared-branch', action='store_true', help='Check two components using the same ref before and after a Git push')
    options = parser.parse_args()
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    options.runner = options.runner.resolve()
    with tempfile.TemporaryDirectory(prefix='ci-component-') as work:
        root, env = Path(work), os.environ.copy()
        trace, server_env = trace_git_refs(root, env) if options.shared_branch and not options.base else (None, env)
        with server(root, server_env, options.base) as (base, owner, token):
            report = exercise(options, root, server_env, base, owner, token, trace)
    options.output.write_text(json.dumps(report, indent=2) + '\n')
