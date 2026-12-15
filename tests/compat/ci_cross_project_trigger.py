"""Run a normal multi-project bridge against disposable stock CE and Forge."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from urllib.parse import urlencode
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

MARKER = b'cross-project-trigger-verified'


def exercise(args, root, env, base, owner, token):
    label = 'cross-project-' + uuid4().hex[:8]
    if args.base:
        peer, peer_token = env['QA_PEER_USERNAME'], env['QA_PEER_TOKEN']
    else:
        peer = 'bridge-peer'
        peer_token = smoke.run(smoke.BINARY, 'create-user', peer, env=env).stdout.decode().strip()

    def call(path, method='GET', payload=None, expected=200, credential=token):
        code, result = api(base, credential, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    def commit(work):
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=CI QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Cross-project CI fixture', cwd=work)
        return git(work, 'rev-parse', 'HEAD')

    def push(work, project, ref, username=owner, credential=token, skip_ci=False):
        options = ['-o', 'ci.skip'] if skip_ci else []
        smoke.git(env, 'push', *options, base + '/' + project['path_with_namespace'] + '.git',
                  f'HEAD:refs/heads/{ref}', cwd=work, credentials=smoke.auth(username, credential))

    with ExitStack() as cleanup:
        def project(suffix):
            item = call('/projects', 'POST', {'name': label + '-' + suffix, 'visibility': 'private',
                        'initialize_with_readme': True, 'default_branch': 'main',
                        'auto_devops_enabled': False,
                        'ci_pipeline_variables_minimum_override_role': 'maintainer'}, 201)
            path = f"/projects/{item['id']}"
            cleanup.callback(call, path, 'DELETE', expected=202)
            return item, path

        target, target_path = project('target')
        source, source_path = project('source')
        target_branch = label + '-release'
        target_work = root / 'target'
        smoke.git(env, 'clone', '--branch', 'main', base + '/' + target['path_with_namespace'] + '.git',
                  target_work, credentials=smoke.auth(owner, token))
        (target_work / 'variants').mkdir()
        call(target_path + '/variables', 'POST', {'key': 'BRIDGE_VARIANT', 'value': 'default'}, 201)
        (target_work / '.gitlab-ci.yml').write_text("""
spec:
  inputs:
    release_mode:
      default: main
---
include: {local: 'variants/$BRIDGE_VARIANT.yml'}
variables:
  BRIDGE_INPUT: '$[[ inputs.release_mode ]]'
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "pipeline"'
""")
        for branch, variant, mode in [('main', 'default', 'main'), (target_branch, 'selected', 'stable')]:
            (target_work / f'variants/{variant}.yml').write_text(f"""run_{variant}:
  tags: [{label}-{variant}]
  script:
    - test "$CI_PIPELINE_SOURCE" = pipeline
    - test "$CI_COMMIT_REF_NAME" = {branch}
    - test "$BRIDGE_VARIANT" = {variant}
    - test "$BRIDGE_INPUT" = {mode}
    - echo {MARKER.decode()}
""")
        main_sha = commit(target_work)
        push(target_work, target, 'main')
        (target_work / 'release-marker').write_text('release branch')
        selected_sha = commit(target_work)
        push(target_work, target, target_branch)

        def branch_visible(branch, sha):
            def visible():
                code, data = api(base, token, target_path + f'/repository/branches/{branch}')
                return code == 200 and data['commit']['id'] == sha

            wait_for(visible, f'target branch {branch} is not visible')

        branch_visible('main', main_sha)
        branch_visible(target_branch, selected_sha)
        call(target_path + '/protected_branches', 'POST', {'name': target_branch,
             'push_access_level': 40, 'merge_access_level': 40}, 201)

        work = root / 'source'
        smoke.git(env, 'init', '-b', 'main', work)
        project_expr, branch_expr = target['path_with_namespace'], target_branch
        if args.dynamic_target:
            project_expr = '${CI_PROJECT_NAMESPACE}/$BRIDGE_TARGET_PROJECT'
            branch_expr = '%BRIDGE_TARGET_BRANCH%'
            for key, value in [('BRIDGE_TARGET_PROJECT', target['path']), ('BRIDGE_TARGET_BRANCH', target_branch)]:
                call(source_path + '/variables', 'POST', {'key': key, 'value': value}, 201)
        explicit = f"""bridge:
  variables: {{BRIDGE_VARIANT: selected}}
  trigger:
    project: '{project_expr}'
    branch: '{branch_expr}'
    inputs: {{release_mode: stable}}
"""
        shorthand = f"bridge: {{trigger: '{project_expr}'}}\n"

        def run_bridge(name, config, *, failure=None, username=owner, credential=token, variables=None):
            branch = label + '-' + name
            (work / '.gitlab-ci.yml').write_text(config)
            (work / 'case.txt').write_text(name)
            sha = commit(work)
            push(work, source, branch, username, credential, skip_ci=variables is not None)
            if variables is None:
                query = urlencode({'ref': branch, 'sha': sha, 'source': 'push'})
                pipeline, = wait_for(lambda: call(source_path + '/pipelines?' + query),
                                     'source push pipeline did not appear')
            else:
                def visible():
                    code, data = api(base, credential, source_path + f'/repository/branches/{branch}')
                    return code == 200 and data['commit']['id'] == sha

                wait_for(visible, 'source API fixture branch is not visible')
                pipeline = call(source_path + '/pipeline', 'POST', {'ref': branch, 'variables': variables},
                                201, credential)
            path = source_path + f"/pipelines/{pipeline['id']}"

            def bridge():
                jobs = call(path + '/bridges')
                if not jobs:
                    return None
                job, = jobs
                if job['status'] in ('failed', 'success'):
                    return job
                return None

            job = wait_for(bridge, 'multi-project bridge did not settle')
            if failure:
                assert (job['status'], job.get('failure_reason')) == ('failed', failure), job
                assert job['downstream_pipeline'] is None
            else:
                assert job['status'] == 'success' and job['downstream_pipeline'], job
                assert call(path + '/jobs') == []
            return job, path

        def verify_job(name, variant, config, ref, sha, variables=None):
            job, source_pipeline = run_bridge(name, config, variables=variables)
            linked = job['downstream_pipeline']
            assert (linked['project_id'], linked['ref'], linked['sha']) == (target['id'], ref, sha), linked
            pipeline = call(target_path + f"/pipelines/{linked['id']}")
            assert pipeline['source'] == 'pipeline'
            assert run_job(root, env, base, token, target['id'], ref, f'{label}-{variant}', args.runner,
                           {'run_' + variant}, trace_marker=MARKER, pipeline_source='pipeline')
            wait_for(lambda: call(target_path + f"/pipelines/{linked['id']}")['status'] == 'success',
                     'linked target pipeline did not succeed')
            return source_pipeline

        verify_job('default', 'default', shorthand, 'main', main_sha)
        source_pipeline = verify_job('selected', 'selected', explicit, target_branch, selected_sha)
        if args.dynamic_target:
            api_config = explicit.replace('BRIDGE_VARIANT: selected', 'BRIDGE_VARIANT: default')
            api_config = api_config.replace('release_mode: stable', 'release_mode: main')
            verify_job('api-override', 'default', api_config, 'main', main_sha,
                       [{'key': 'BRIDGE_TARGET_BRANCH', 'value': 'main'}])
            run_bridge('missing-project', explicit.replace(project_expr, '$UNSET_QA_PROJECT'),
                       failure='downstream_project_trigger_resolved_to_empty')

        peer_id = call('/user', credential=peer_token)['id']
        call(source_path + '/members', 'POST', {'user_id': peer_id, 'access_level': 30}, 201)
        call(target_path, expected=404, credential=peer_token)
        visible, = call(source_pipeline + '/bridges', credential=peer_token)
        run_bridge('no-target-role', explicit, failure='downstream_bridge_project_not_found',
                   username=peer, credential=peer_token)
        call(target_path + '/members', 'POST', {'user_id': peer_id, 'access_level': 30}, 201)
        run_bridge('protected-target', explicit, failure='insufficient_bridge_permissions',
                   username=peer, credential=peer_token)
        run_bridge('variable-policy', explicit.replace(f"branch: '{branch_expr}'", "branch: 'main'"),
                   failure='insufficient_bridge_permissions', username=peer, credential=peer_token)
        rows = call(target_path + '/pipelines?source=pipeline')
        assert len(rows) == (3 if args.dynamic_target else 2)
    report = {
        'shorthand_runs_target_default_branch': True,
        'explicit_branch_and_forwarded_yaml_variable_choose_target_configuration': True,
        'official_runner_checks_out_target_revision': True,
        'explicit_downstream_input_reaches_target_and_default_applies_to_shorthand': True,
        'source_developer_without_target_access_cannot_trigger_target': True,
        'target_developer_cannot_trigger_protected_target_ref': True,
        'target_variable_policy_blocks_forwarding_without_creating_jobs': True,
        'bridge_metadata_visible_to_source_only_member': visible['downstream_pipeline'] is not None,
    }
    if args.dynamic_target:
        report.update(
            project_path_uses_predefined_namespace_and_source_setting=True,
            explicit_target_ref_uses_source_setting=True,
            api_override_selects_target_branch_with_pipeline_forwarding_disabled=True,
            missing_project_after_expansion_does_not_create_a_target=True,
        )
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable CE with QA_USERNAME, QA_TOKEN and QA_PEER_*')
    parser.add_argument('--dynamic-target', action='store_true',
                        help='Resolve the cross-project path and branch from source variables')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-cross-project-trigger-') as (root, env, base, actor, token):
        report = exercise(args, root, env, base, actor, token)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: multi-project bridge, target access, and official Runner')
