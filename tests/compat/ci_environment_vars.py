"""Run real jobs comparing environment-scoped project variables with stock CE."""
import argparse
import json
from pathlib import Path
from urllib.parse import quote, urlencode
import uuid

from ci_rules import run_job
from run import api, disposable_server, smoke


def exercise(root, env, base, username, token, existing, runner):
    label = 'ci-environment-' + uuid.uuid4().hex[:8]
    if existing:
        status, project = api(base, token, '/projects/' + quote(existing, safe=''))
        assert status == 200, status
    else:
        status, project = api(base, token, '/projects', 'POST', {
            'name': label, 'visibility': 'private', 'auto_devops_enabled': False,
        })
        assert status == 201, status
    assert project['visibility'] == 'private'
    target = f"/projects/{project['id']}/variables"
    branch = 'QA/review_' + label.removeprefix('ci-environment-') + '.check'
    slug = branch.lower().translate(str.maketrans('/_.', '---'))
    choice, blocked = 'QA_' + uuid.uuid4().hex[:10].upper(), 'QA_' + uuid.uuid4().hex[:10].upper()
    work = root / 'repo'
    smoke.git(env, 'init', '-b', branch, work)
    secret_scopes = [
        (choice, '*', 'global', False),
        (choice, 'review/*', 'wildcard', False),
        (choice, 'review/app', 'exact', False),
        (blocked, 'review/app', 'restricted', True),
        (blocked, 'review_app', 'literal_wildcard_character', False),
    ]
    cleanup = []
    try:
        for key, scope, value, protected in secret_scopes:
            status, _ = api(base, token, target, 'POST', {
                'key': key, 'value': value, 'environment_scope': scope, 'protected': protected,
            })
            assert status == 201, status
            cleanup.append(f'{target}/{key}?' + urlencode({'filter[environment_scope]': scope}))
        config = f'''
default:
  tags: [{label}]
variables:
  TARGET_AREA: '$AREA_NAME'
  AREA_NAME: other
exact:
  environment:
    name: review/app
    action: prepare
    url: https://example.invalid/review
  script:
    - test "${choice}" = exact
    - test "$CI_ENVIRONMENT_NAME" = review/app
    - test "$CI_ENVIRONMENT_ACTION" = prepare
    - test "$CI_ENVIRONMENT_URL" = https://example.invalid/review
    - test -z "${{{blocked}:-}}"
    - echo workflow-rule-variable-verified
prefix:
  environment: review/$TARGET_AREA
  script:
    - test "${choice}" = wildcard
    - test "$CI_ENVIRONMENT_NAME" = review/other
    - echo workflow-rule-variable-verified
slug:
  environment: review/$CI_COMMIT_REF_SLUG
  script:
    - test "${choice}" = wildcard
    - test "$CI_ENVIRONMENT_NAME" = review/{slug}
    - test "$CI_COMMIT_REF_SLUG" = {slug}
    - echo workflow-rule-variable-verified
ordinary:
  script:
    - test "${choice}" = global
    - test -z "${{CI_ENVIRONMENT_NAME:-}}"
    - echo workflow-rule-variable-verified
excluded:
  rules:
    - when: never
  environment: review/$UNDEFINED_ENVIRONMENT
  script: echo this job must stay excluded
'''
        (work / '.gitlab-ci.yml').write_text(config)
        status, lint = api(base, token, f"/projects/{project['id']}/ci/lint", 'POST', {
            'content': config, 'include_jobs': True,
        })
        assert status == 200 and lint['valid'], status
        assert {job['name']: job['environment'] for job in lint['jobs']} == {
            'exact': 'review/app', 'prefix': 'review/$TARGET_AREA',
            'slug': 'review/$CI_COMMIT_REF_SLUG', 'ordinary': None,
            'excluded': 'review/$UNDEFINED_ENVIRONMENT',
        }
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=CI Environment QA', '-c', 'user.email=qa@example.test',
                  'commit', '-m', 'Verify project variables by job environment', cwd=work)
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, f'HEAD:refs/heads/{branch}', cwd=work, credentials=smoke.auth(username, token))
        passed = run_job(root, env, base, token, project['id'], branch, label, runner, {'exact', 'prefix', 'slug', 'ordinary'})
        scope = f"/projects/{project['id']}"
        code, pipelines = api(base, token, scope + '/pipelines?' + urlencode({'ref': branch}))
        assert code == 200 and len(pipelines) == 1
        code, jobs = api(base, token, scope + f"/pipelines/{pipelines[0]['id']}/jobs")
        assert code == 200, code
        finished = next(job for job in jobs if job['name'] == 'slug')
        code, retry = api(base, token, scope + f"/jobs/{finished['id']}/retry", 'POST')
        assert code == 201 and retry['id'] != finished['id'], code
        run_job(root, env, base, token, project['id'], branch, label, runner)
        code, saved = api(base, token, scope + f"/jobs/{retry['id']}")
        assert code == 200 and saved['status'] == 'success', code
        return {'four_jobs_passed': passed, 'ci_lint_environment_matches': True,
                'scope_precedence': ['global', 'wildcard', 'exact'],
                'dynamic_env_and_retry_match': True,
                'ordinary_job_has_no_environment': True, 'protected_variable_excluded_on_this_ref': True}
    finally:
        for path in cleanup:
            status, _ = api(base, token, path, 'DELETE')
            assert status == 204, status


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--project')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    with disposable_server(args.base, prefix='ci-environment-qa-') as (root, env, base, username, token):
        report = exercise(root, env, base, username, token, args.project, args.runner)
    if args.output:
        args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: official Runner received exact, wildcard and global environment variables with protected scope checks')
