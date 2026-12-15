"""Compare conditional CI input validation and job execution with stock CE."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import urlencode
from uuid import uuid4

from ci_deployments import wait_for
from ci_pipeline_inputs import request
from ci_rules import run_job
from run import PIN, git, server, smoke

MARKER = b'conditional-pipeline-inputs-verified'


def exercise(root, env, base, actor, token, runner):
    label = 'conditional-inputs-' + uuid4().hex[:10]

    def call(path, method='GET', payload=None, expected=200):
        code, body = request(base, token, path, method, payload)
        assert code == expected, (method, path, code, expected, body[:450])
        return json.loads(body) if body else None

    with ExitStack() as cleanup:
        project = call('/projects', 'POST', {
            'name': label, 'visibility': 'private', 'default_branch': 'main',
            'initialize_with_readme': True, 'auto_devops_enabled': False,
        }, 201)
        scope = f"/projects/{project['id']}"
        cleanup.callback(call, scope, 'DELETE', expected=202)
        content = f"""\
spec:
  inputs:
    environment:
      options: [development, staging, production]
      default: development
    pool:
      options: [primary, secondary]
      default: primary
    allow_large:
      type: boolean
      default: true
    size:
      rules:
        - if: $[[ inputs.environment ]] == 'production' && $[[ inputs.pool ]] == 'primary' && !!$[[ inputs.allow_large ]]
          options: [large, xlarge]
          default: large
        - if: $[[ inputs.environment ]] == 'production'
          options: [medium]
          default: medium
        - if: $[[ inputs.environment ]] == 'development'
          options: [small]
          default: small
        - default: null
---
default:
  tags: ['{label}']
'size-$[[ inputs.environment ]]-$[[ inputs.pool ]]-$[[ inputs.size ]]':
  script:
    - 'case "$CI_COMMIT_REF_NAME" in
      defaults) test "$[[ inputs.size ]]" = small ;;
      production) test "$[[ inputs.size ]]" = xlarge ;;
      first-match) test "$[[ inputs.size ]]" = large ;;
      second-match) test "$[[ inputs.size ]]" = medium ;;
      flag-disabled) test "$[[ inputs.size ]]" = medium ;;
      fallback) test "$[[ inputs.size ]]" = custom ;;
      empty-fallback) test -z "$[[ inputs.size ]]" ;;
      empty-uses-default) test "$[[ inputs.size ]]" = large ;;
      *) exit 1 ;; esac'
    - echo {MARKER.decode()}
"""
        valid = call(scope + '/ci/lint', 'POST', {'content': content, 'include_jobs': True})
        assert valid['valid'] and valid['errors'] == [], valid
        assert [job['name'] for job in valid['jobs']] == ['size-development-primary-small'], valid

        invalid_lint = [
            (content.replace('    size:\n', '    size:\n      default: small\n'), 'rules'),
            (content.replace('    size:\n', '    size:\n      options: [small]\n'), 'rules'),
            (content.replace('          default: large\n', ''), 'default'),
            (content.replace('          default: large\n', '          default: small\n'), 'options'),
            (content.replace("== 'development'", "= 'development'"), 'expression'),
        ]
        for invalid, diagnostic in invalid_lint:
            result = call(scope + '/ci/lint', 'POST', {'content': invalid})
            assert not result['valid'] and any(diagnostic in entry for entry in result['errors']), result

        work = root / 'fixture'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(content)
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=CI Input QA', '-c', 'user.email=ci-input@example.invalid',
                  'commit', '-m', 'Conditional pipeline inputs fixture', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        cases = [
            ('defaults', {}, 'size-development-primary-small'),
            ('production', {'environment': 'production', 'size': 'xlarge'},
             'size-production-primary-xlarge'),
            ('first-match', {'environment': 'production'}, 'size-production-primary-large'),
            ('second-match', {'environment': 'production', 'pool': 'secondary'},
             'size-production-secondary-medium'),
            ('flag-disabled', {'environment': 'production', 'allow_large': False},
             'size-production-primary-medium'),
            ('fallback', {'environment': 'staging', 'size': 'custom'}, 'size-staging-primary-custom'),
            ('empty-fallback', {'environment': 'staging'}, 'size-staging-primary-'),
            ('empty-uses-default', {'environment': 'production', 'size': ''},
             'size-production-primary-large'),
        ]
        smoke.git(env, 'push', '-o', 'ci.skip', base + '/' + project['path_with_namespace'] + '.git',
                  *(f'HEAD:refs/heads/{ref}' for ref, _, _ in cases),
                  cwd=work, credentials=smoke.auth(actor, token))
        for ref, _, _ in cases:
            branch = scope + '/repository/branches/' + ref
            wait_for(lambda: request(base, token, branch)[0] == 200, 'pushed branch')
        rejected = call(scope + '/pipeline', 'POST', {
            'ref': 'production', 'inputs': {'environment': 'production', 'size': 'small'},
        }, 400)
        assert any('list of allowed options' in error for error in rejected['message']['base']), rejected
        query = urlencode({'ref': 'production', 'source': 'api'})
        assert call(scope + '/pipelines?' + query) == []

        observed = {}
        for ref, inputs, expected in cases:
            pipeline = call(scope + '/pipeline', 'POST', {'ref': ref, 'inputs': inputs}, 201)
            path = scope + f"/pipelines/{pipeline['id']}"
            assert pipeline['sha'] == sha and pipeline['source'] == 'api', pipeline
            jobs = call(path + '/jobs')
            assert [job['name'] for job in jobs] == [expected], (ref, jobs)
            run_job(root, env, base, token, project['id'], ref, label, runner,
                    {expected}, MARKER, 'api')
            wait_for(lambda: call(path)['status'] == 'success', 'completed API pipeline')
            observed[ref] = expected
        return {
            'upstream': PIN,
            'lint_name_instantiated': 'size-development-primary-small',
            'invalid_lint_definitions_rejected': len(invalid_lint),
            'inactive_option_rejected_without_pipeline': True,
            'official_runner_successful_jobs': observed,
        }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    env = os.environ.copy()
    with tempfile.TemporaryDirectory() as workspace:
        root = Path(workspace)
        with server(root, env, args.base) as (base, actor, token):
            result = exercise(root, env, base, actor, token, args.runner.resolve())
    args.output.write_text(json.dumps(result, indent=2) + '\n')
