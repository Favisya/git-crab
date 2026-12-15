"""Compare a local child pipeline with the pinned CE and official Runner."""
import argparse
import json
from pathlib import Path
import time
from urllib.parse import quote, urlencode
from uuid import uuid4

from ci_rules import run_job
from run import api, disposable_server, smoke


def exercise(root, env, base, username, token, args):
    label = 'ci-child-' + uuid4().hex[:8]
    entry_key = 'QA_CHILD_ENTRY_' + label.rsplit('-', 1)[1].upper()

    def call(path, method='GET', data=None, expected=200):
        code, outcome = api(base, token, path, method, data)
        assert code == expected, (method, path, code, expected)
        return outcome

    def wait(check, description):
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            if outcome := check():
                return outcome
            time.sleep(.25)
        raise AssertionError(description)

    if args.project:
        project = call('/projects/' + quote(args.project, safe=''))
    else:
        project = call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                            'initialize_with_readme': True}, 201)
    assert project['visibility'] == 'private'
    scope = f"/projects/{project['id']}"
    remote = base + '/' + project['path_with_namespace'] + '.git'
    work = root / 'client'
    branches = set()

    def publish(branch, message):
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=Child QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', message, cwd=work)
        sha = smoke.git(env, 'rev-parse', 'HEAD', cwd=work).stdout.decode().strip()
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + branch, cwd=work,
                  credentials=smoke.auth(username, token))
        branches.add(branch)
        return sha

    def query(**attributes):
        return call(scope + '/pipelines?' + urlencode(attributes))

    smoke.git(env, 'init', '-b', 'main', work)
    (work / 'ci').mkdir()
    (work / 'version.txt').write_text('old\n')
    includes = ['ci/child.yml']
    check_merge = ''
    if args.include_count == 3:
        includes = ['ci/base.yml', 'ci/child.yml', 'ci/override.yml']
        (work / 'ci/base.yml').write_text('variables:\n  CHILD_BASE: shared\n  CHILD_ORDER: first\n'
                                        'child-job:\n  script: exit 13\n')
        (work / 'ci/override.yml').write_text('variables:\n  CHILD_ORDER: final\n')
        check_merge = '\n    - test "$CHILD_BASE" = shared\n    - test "$CHILD_ORDER" = final'
    bridge_variables = ''
    nested_include = ''
    if args.variable_includes:
        includes[includes.index('ci/child.yml')] = '$' + entry_key
        bridge_variables = '  variables: {CHILD_PART: selected}\n'
        nested_include = "include: {local: 'ci/$CHILD_PART.yml'}"
        (work / 'ci/selected.yml').write_text('variables: {CHILD_VARIANT: selected_at_parent}\n')
        (work / 'ci/fallback.yml').write_text('variables: {CHILD_VARIANT: wrong_source}\n')
        check_merge += '\n    - test "$CHILD_VARIANT" = selected_at_parent'
    listings = '\n'.join(f'      - local: {name}' for name in includes)
    (work / '.gitlab-ci.yml').write_text(f'''
stages: [prepare, trigger]
gate:
  stage: prepare
  when: manual
  allow_failure: false
  tags: [{label}-gate]
  script: echo workflow-rule-variable-verified
local-child:
  stage: trigger
{bridge_variables}  trigger:
    include:
{listings}
''')
    (work / 'ci/child.yml').write_text(f'''
{nested_include}
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "parent_pipeline"'
child-job:
  tags: [{label}-child]
  script:
    - test "$CI_PIPELINE_SOURCE" = parent_pipeline
    - test "$(cat version.txt)" = old{check_merge}
    - echo workflow-rule-variable-verified
''')
    settings = []
    try:
        if args.variable_includes:
            for key, value in [(entry_key, 'ci/child.yml'), ('CHILD_PART', 'fallback')]:
                call(scope + '/variables', 'POST', {'key': key, 'value': value}, 201)
                settings.append(key)
        pinned = publish(label, 'Parent and child fixture')
        parent, = wait(lambda: query(ref=label, sha=pinned), 'parent pipeline was not created')
        parent_path = scope + f"/pipelines/{parent['id']}"

        def manual_gate():
            jobs = call(parent_path + '/jobs')
            return jobs[0] if jobs and jobs[0]['status'] == 'manual' else None

        gate = wait(manual_gate, 'parent gate was not available')
        assert gate['name'] == 'gate' and gate['allow_failure'] is False
        blocked, = call(parent_path + '/bridges')
        assert blocked['name'] == 'local-child' and blocked['downstream_pipeline'] is None, blocked
        assert not query(ref=label, source='parent_pipeline')
        (work / 'version.txt').write_text('new\n')
        if args.include_count == 3:
            (work / 'ci/override.yml').write_text('variables:\n  CHILD_ORDER: after-move\n')
        if args.variable_includes:
            (work / 'ci/selected.yml').write_text('variables: {CHILD_VARIANT: selected_at_branch_tip}\n')
        assert publish(label, 'Move the branch without starting another active pipeline [ci skip]') != pinned

        call(scope + f"/jobs/{gate['id']}/play", 'POST')
        assert run_job(root, env, base, token, project['id'], label, label + '-gate', args.runner, {'gate'})

        def downstream():
            bridge, = call(parent_path + '/bridges')
            assert bridge['status'] != 'failed', bridge
            return bridge if bridge['status'] == 'success' and bridge['downstream_pipeline'] else None

        bridge = wait(downstream, 'bridge did not create a child pipeline')
        child = bridge['downstream_pipeline']
        assert child['sha'] == pinned and child['ref'] == label and child['source'] == 'parent_pipeline', child
        assert child['project_id'] == project['id'], child
        trigger, = call(parent_path + '/trigger_jobs')
        assert (trigger['id'], trigger['status'], trigger['downstream_pipeline']['id']) == (
            bridge['id'], 'success', child['id'])
        assert [job['name'] for job in call(parent_path + '/jobs')] == ['gate']
        assert [row['id'] for row in query(ref=label, sha=pinned)] == [parent['id']]
        children = query(ref=label, source='parent_pipeline')
        assert [row['id'] for row in children] == [child['id']]
        wait(lambda: call(parent_path)['status'] == 'success', 'parent waited for its pending child')
        child_path = scope + f"/pipelines/{child['id']}"
        wait(lambda: call(child_path)['status'] == 'pending', 'child did not become pending')
        assert run_job(root, env, base, token, project['id'], label, label + '-child', args.runner,
                       {'child-job'}, pipeline_source='parent_pipeline')

        broken = label + '-missing'
        missing = '    include: ci/missing.yml\n'
        if args.include_count == 3:
            missing = '    include:\n      - local: ci/base.yml\n      - local: ci/missing.yml\n'
        (work / '.gitlab-ci.yml').write_text('broken:\n  trigger:\n' + missing)
        invalid_sha = publish(broken, 'Missing child fixture')
        invalid, = wait(lambda: query(ref=broken, sha=invalid_sha, status='failed'),
                        'missing child file did not fail its parent')
        failed, = call(scope + f"/pipelines/{invalid['id']}/trigger_jobs")
        failed_child = failed['downstream_pipeline']
        assert failed['status'] == 'failed' and failed['failure_reason'] == 'downstream_pipeline_creation_failed'
        assert (failed_child['status'], failed_child['source'], failed_child['sha']) == (
            'failed', 'parent_pipeline', invalid_sha)
        assert call(scope + f"/pipelines/{failed_child['id']}/jobs") == []
        evidence = {'bridge_waits_for_parent_stage': True, 'same_commit_after_the_branch_moves': True,
                    'trigger_jobs_matches_bridges_api': True, 'child_filtered_from_default_pipeline_list': True,
                    'default_bridge_finishes_before_child_execution': True,
                    'official_runner_executed_child_at_pinned_sha': True, 'missing_file_leaves_failed_child': True}
        if args.include_count == 3:
            evidence['three_local_files_merge_in_order_from_pinned_sha'] = True
        if args.variable_includes:
            evidence.update(project_variable_selects_bridge_include=True,
                            forwarded_yaml_replaces_project_variable_in_nested_include=True,
                            variable_selected_file_reads_parent_sha_after_branch_moves=True)
        return evidence
    finally:
        for branch in branches:
            call(scope + '/repository/branches/' + quote(branch, safe=''), 'DELETE', expected=204)
        for key in settings:
            call(scope + '/variables/' + key, 'DELETE', expected=204)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--project', help='Disposable stock CE private project')
    parser.add_argument('--include-count', choices=(1, 3), default=1, type=int)
    parser.add_argument('--variable-includes', action='store_true',
                        help='Use project and forwarded YAML variables in include addresses')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.base and not args.project:
        parser.error('provide a disposable private CE project')
    with disposable_server(args.base, prefix='forge-child-pipeline-') as (root, env, base, username, token):
        report = exercise(root, env, base, username, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: child pipeline, bridge API, pinned Git checkout, and official GitLab Runner')
