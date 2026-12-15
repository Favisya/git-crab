"""Compare resolution and pipeline snapshots around a move of a private template ref."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from urllib.parse import urlencode
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

MARKER = b'moving-template-ref-verified'


def exercise(root, env, base, username, token, args):
    label = 'moving-template-' + uuid4().hex[:8]
    version_ref = label + '-version'
    selected = label + '-selected'
    future = label + '-future'

    def call(path, method='GET', payload=None, code=200):
        status, result = api(base, token, path, method, payload)
        assert status == code, (method, path, status, code)
        return result

    def push(work, project, *refs):
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  *refs, credentials=smoke.auth(username, token), cwd=work)

    def commit(work):
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=CI QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Private template fixture', cwd=work)
        return git(work, 'rev-parse', 'HEAD')

    with ExitStack() as cleanup:
        def project(suffix):
            result = call('/projects', 'POST', {'name': label + '-' + suffix, 'visibility': 'private',
                          'initialize_with_readme': True, 'default_branch': 'main',
                          'auto_devops_enabled': False}, 201)
            path = f"/projects/{result['id']}"
            cleanup.callback(call, path, 'DELETE', code=202)
            return result, path

        template, template_path = project('template')
        consumer, path = project('consumer')
        work = root / 'template'
        auth = smoke.auth(username, token)
        smoke.git(env, 'clone', '--branch', 'main', base + '/' + template['path_with_namespace'] + '.git',
                  work, credentials=auth)
        (work / 'entry.yml').write_text('include: {local: /support.yml}\n')

        def template_commit(version):
            (work / 'support.yml').write_text(f"""{version}_template:
  tags: [{label}-{version}]
  script: echo {MARKER.decode()}-{version}
""")
            return commit(work)

        initial = template_commit('old')
        smoke.git(env, 'tag', version_ref, initial, cwd=work)
        push(work, template, 'HEAD:refs/heads/main', f'HEAD:refs/heads/{version_ref}',
             f'refs/tags/{version_ref}:refs/tags/{version_ref}')

        def branch_ready(ref, sha):
            def visible():
                code, branch = api(base, token, template_path + f'/repository/branches/{ref}')
                return code == 200 and branch['commit']['id'] == sha

            wait_for(visible, f'template branch {ref} did not resolve to the new commit')

        branch_ready(version_ref, initial)
        call(path + '/variables', 'POST', {'key': 'QA_TEMPLATE_REF', 'value': f'refs/heads/{version_ref}'}, 201)

        def yaml(ref, project_name=None):
            fields = {'project': project_name or template['path_with_namespace'], 'file': '/entry.yml'}
            if ref is not None:
                fields['ref'] = ref
            return 'include: [' + json.dumps(fields) + ']\n'

        config = yaml('$QA_TEMPLATE_REF')
        consumer_checkout = root / 'consumer'
        smoke.git(env, 'init', '-b', 'main', consumer_checkout)
        (consumer_checkout / '.gitlab-ci.yml').write_text(config)
        consumer_sha = commit(consumer_checkout)
        push(consumer_checkout, consumer, f'HEAD:refs/heads/{selected}')

        def pipeline(ref):
            lookup = path + '/pipelines?' + urlencode({'ref': ref, 'sha': consumer_sha, 'source': 'push'})

            def compiled():
                rows = call(lookup)
                if not rows:
                    return None
                record, = rows
                assert record['status'] not in ('failed', 'canceled', 'skipped'), record['status']
                return record['id'] if record['status'] == 'pending' else None

            return wait_for(compiled, f'push pipeline {ref} did not reach pending')

        saved = pipeline(selected)
        updated = template_commit('new')
        push(work, template, 'HEAD:refs/heads/main', f'HEAD:refs/heads/{version_ref}')
        branch_ready(version_ref, updated)
        branch_ready('main', updated)
        push(consumer_checkout, consumer, f'HEAD:refs/heads/{future}')
        refreshed = pipeline(future)
        assert refreshed != saved

        def lint(ref, project_name=None):
            result = call(path + '/ci/lint', 'POST', {'content': yaml(ref, project_name), 'ref': selected,
                          'dry_run': True, 'include_jobs': True})
            if not result['valid']:
                return 'missing' if result['errors'] else 'invalid_without_diagnostic'
            job, = result['jobs']
            version = job['name'].removesuffix('_template')
            nested, = (item for item in result['includes'] if item['type'] == 'local')
            assert nested['context_sha'] == {'old': initial, 'new': updated}[version], nested
            return version

        variants = {
            'branch_from_variable_after_move': lint('$QA_TEMPLATE_REF'),
            'explicit_branch_after_move': lint(f'refs/heads/{version_ref}'),
            'tag_with_same_name_still_points_to_old_commit': lint(f'refs/tags/{version_ref}'),
            'pinned_sha': lint(initial),
            'default_head': lint(None),
            'explicit_head': lint('HEAD'),
            'unqualified_ref_with_branch_and_tag': lint(version_ref),
            'abbreviated_commit_sha': lint(initial[:12]),
            'case_insensitive_project_path': lint(initial, template['path_with_namespace'].upper()),
        }
        assert variants['branch_from_variable_after_move'] == variants['explicit_branch_after_move'] == 'new'
        assert variants['tag_with_same_name_still_points_to_old_commit'] == variants['pinned_sha'] == 'old'
        assert variants['default_head'] == variants['explicit_head'] == 'new'
        assert variants['unqualified_ref_with_branch_and_tag'] == 'old'
        assert variants['abbreviated_commit_sha'] == variants['case_insensitive_project_path'] == 'old'
        for ref, version in [(selected, 'old'), (future, 'new')]:
            assert run_job(root, env, base, token, consumer['id'], ref, f'{label}-{version}',
                           args.runner, {version + '_template'}, trace_marker=MARKER + b'-' + version.encode(),
                           pipeline_source='push')
        return {'selected_template_versions': variants,
                'queued_pipeline_keeps_old_yaml_after_template_moves': True,
                'new_pipeline_loads_moved_branch': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE using QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-moving-template-ref-') as (root, env, base, actor, token):
        report = exercise(root, env, base, actor, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: moving private template refs and retained Runner configuration')
