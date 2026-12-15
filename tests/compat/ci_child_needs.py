"""Compare Runner artifacts transferred by needs:pipeline:job with stock CE."""
import argparse
import json
from pathlib import Path
import time
from urllib.parse import quote, urlencode
from uuid import uuid4

from ci_rules import run_job
from run import api, disposable_server, smoke


def exercise(root, env, base, username, token, args):
    label = 'ci-cross-needs-' + uuid4().hex[:8]
    branches = []

    def call(path, method='GET', data=None, expected=200):
        status, body = api(base, token, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    project = (call('/projects/' + quote(args.project, safe='')) if args.project else
               call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                          'initialize_with_readme': True}, 201))
    assert project['visibility'] == 'private'
    scope = f"/projects/{project['id']}"
    remote = base + '/' + project['path_with_namespace'] + '.git'
    work = root / 'client'
    smoke.git(env, 'init', '-b', 'main', work)

    def wait(check, message):
        deadline = time.monotonic() + 50
        while time.monotonic() < deadline:
            if item := check():
                return item
            time.sleep(.25)
        raise AssertionError(message)

    def publish(case, child):
        branch = label + '-' + case
        runner_tag = branch + '-child'
        (work / '.gitlab-ci.yml').write_text(f'''
stages: [build, trigger]
produce:
  stage: build
  tags: [{branch}]
  script:
    - echo "$CI_PIPELINE_ID" > payload.txt
    - echo workflow-rule-variable-verified
  artifacts:
    paths: [payload.txt]
launch:
  stage: trigger
  variables:
    PARENT_PIPELINE_ID: $CI_PIPELINE_ID
    SOURCE_JOB: produce
  trigger:
    include: child.yml
''')
        (work / 'child.yml').write_text(f'default: {{tags: [{runner_tag}]}}\n' + child)
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=Child Needs QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Cross-pipeline artifacts fixture', cwd=work)
        sha = smoke.git(env, 'rev-parse', 'HEAD', cwd=work).stdout.decode().strip()
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + branch, cwd=work,
                  credentials=smoke.auth(username, token))
        branches.append(branch)
        query = urlencode({'ref': branch, 'sha': sha, 'source': 'push'})
        parent, = wait(lambda: call(scope + '/pipelines?' + query), 'parent pipeline not created')
        assert run_job(root, env, base, token, project['id'], branch, branch, args.runner, {'produce'})

        def child_created():
            entries = call(scope + f"/pipelines/{parent['id']}/bridges")
            if entries and entries[0]['status'] in ('success', 'failed'):
                bridge, = entries
                assert bridge['status'] == 'success' and bridge['downstream_pipeline'], bridge
                return bridge['downstream_pipeline']
            return None

        child = wait(child_created, 'bridge did not create the child')
        assert (child['source'], child['ref'], child['sha']) == ('parent_pipeline', branch, sha)
        return parent['id'], branch, runner_tag, scope + f"/pipelines/{child['id']}"

    try:
        original, branch, tag, allowed = publish('allowed', '''
stages: [hold, test]
gate:
  stage: hold
  when: manual
  allow_failure: false
  script: echo cross-pipeline-gate-verified
local-source:
  needs: []
  script:
    - echo local > payload.txt
    - echo workflow-rule-variable-verified
  artifacts:
    paths: [payload.txt]
verify:
  needs:
    - job: local-source
    - pipeline: $PARENT_PIPELINE_ID
      job: $SOURCE_JOB
  script:
    - test "$(cat payload.txt)" = "$PARENT_PIPELINE_ID"
    - test "$CI_PIPELINE_ID" != "$PARENT_PIPELINE_ID"
    - echo workflow-rule-variable-verified
optional:
  needs:
    - pipeline: ${PARENT_PIPELINE_ID}
      job: absent
      optional: true
  script:
    - test ! -e payload.txt
    - echo workflow-rule-variable-verified
''')
        lint = call(scope + '/ci/lint', 'POST', {'content': (work / 'child.yml').read_text(),
                                                 'include_jobs': True})
        assert lint['valid'], lint
        needs = {job['name']: job['needs'] for job in lint['jobs']}
        assert needs['verify'] == [{'name': 'local-source', 'artifacts': True, 'optional': False}], needs
        assert needs['optional'] is None, needs
        assert run_job(root, env, base, token, project['id'], branch, tag, args.runner,
                       {'verify', 'optional', 'local-source'}, pipeline_source='parent_pipeline')
        gate = next(job for job in call(allowed + '/jobs') if job['name'] == 'gate')
        assert gate['status'] == 'manual', gate
        call(scope + f"/jobs/{gate['id']}/play", 'POST')
        assert run_job(root, env, base, token, project['id'], branch, tag, args.runner,
                       {'gate'}, trace_marker=b'cross-pipeline-gate-verified', pipeline_source='parent_pipeline')
        wait(lambda: call(allowed)['status'] == 'success', 'allowed child was not successful')
        original_job = next(job for job in call(allowed + '/jobs') if job['name'] == 'verify')
        retried = call(scope + f"/jobs/{original_job['id']}/retry", 'POST', expected=201)
        assert retried['id'] != original_job['id']
        assert run_job(root, env, base, token, project['id'], branch, tag, args.runner,
                       pipeline_source='parent_pipeline')
        assert call(scope + f"/jobs/{retried['id']}")['status'] == 'success'

        _, branch, tag, denied = publish('denied', f'''
foreign:
  needs:
    - pipeline: "{original}"
      job: produce
  script: exit 71
foreign-optional:
  needs:
    - pipeline: "{original}"
      job: absent
      optional: true
  script: exit 72
self:
  needs:
    - pipeline: $CI_PIPELINE_ID
      job: foreign
  script: exit 73
''')
        assert run_job(root, env, base, token, project['id'], branch, tag, args.runner,
                       {'foreign', 'foreign-optional', 'self'}, trace_marker=None,
                       pipeline_source='parent_pipeline', expected_status='failed')
        failed = call(denied + '/jobs')
        assert all(job.get('failure_reason') == 'missing_dependency_failure' for job in failed), failed
        assert all(job.get('runner') is None for job in failed), failed
        return {'parent_id_and_job_name_variables_resolved': True,
                'ci_lint_preserves_only_local_needs_in_metadata': True,
                'runner_downloads_parent_archive': True,
                'parent_archive_is_applied_after_same_pipeline_archive': True,
                'external_needs_do_not_wait_for_unrelated_local_stage': True,
                'retried_consumer_receives_its_own_artifact_access': True,
                'optional_absent_job_within_family_allowed': True,
                'unrelated_and_current_pipeline_refs_rejected': True,
                'optional_unrelated_pipeline_rejected': True,
                'failed_jobs_never_assigned': True}
    finally:
        for branch in reversed(branches):
            call(scope + '/repository/branches/' + quote(branch, safe=''), 'DELETE', expected=204)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--project', help='Disposable private stock CE project')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.base and not args.project:
        parser.error('provide a disposable private CE project')
    with disposable_server(args.base, prefix='forge-child-needs-') as (root, env, base, owner, token):
        report = exercise(root, env, base, owner, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: parent Runner archive, hierarchy checks and optional dependencies')
