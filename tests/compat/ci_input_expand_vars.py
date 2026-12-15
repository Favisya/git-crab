"""Compare expand_vars against CE with real Git, CI Lint, and the official Runner."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import time
from urllib.parse import urlencode
from uuid import uuid4

from ci_pipeline_inputs import request
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

MARKER = b'input-expand-vars-runner-verified'


def exercise(root, env, base, actor, token, runner):
    branch = 'expand-inputs-' + uuid4().hex[:8]
    masked = 'labMaskedValue-' + uuid4().hex
    protected = 'lapProtectedValue-' + uuid4().hex

    def call(path, method='GET', data=None, expected=200):
        status, body = request(base, token, path, method, data)
        if status != expected:
            safe = body.replace(masked, '[masked]').replace(protected, '[protected]')
            raise AssertionError((method, path, status, expected, safe[:300]))
        return json.loads(body) if body else None

    project = call('/projects', 'POST', {
        'name': branch, 'visibility': 'private', 'initialize_with_readme': True,
        'default_branch': 'main', 'auto_devops_enabled': False,
        'ci_pipeline_variables_minimum_override_role': 'maintainer',
    }, 201)
    scope = f"/projects/{project['id']}"
    with ExitStack() as cleanup:
        cleanup.callback(call, scope, 'DELETE', expected=202)
        policy = {'ci_pipeline_variables_minimum_override_role': 'maintainer'}
        assert call(scope, 'PUT', policy)[next(iter(policy))] == 'maintainer'
        for name, value, policy in [
            ('FORGE_INTERPOLATION', 'project', {}),
            ('FORGE_NESTED', '$FORGE_INTERPOLATION', {}),
            ('FORGE_MASKED', masked, {'masked': True}),
            ('FORGE_PROTECTED', protected, {'protected': True}),
        ]:
            call(scope + '/variables', 'POST', {
                'key': name, 'value': value, 'raw': True, **policy,
            }, 201)

        work = root / 'fixture'
        smoke.git(env, 'init', '-b', branch, work)

        def configuration(template, rest=False):
            spec = {'spec': {'inputs': {'template': {'default': template}}}}
            job = {'tags': [branch], 'script': [
                'set -- $[[ inputs.template | expand_vars | posix_escape ]]',
            ]}
            if rest:
                job['script'] += [
                    'test "$#" -eq 1',
                    """test "$1" = 'override/override/override/$FORGE_INTERPOLATION/%FORGE_ABSENT%'""",
                    'echo ' + MARKER.decode(),
                ]
            return json.dumps(spec) + '\n---\n' + json.dumps({'check': job})

        template = '$FORGE_INTERPOLATION/${FORGE_INTERPOLATION}/%FORGE_INTERPOLATION%/$FORGE_NESTED/%FORGE_ABSENT%'
        (work / '.gitlab-ci.yml').write_text(configuration(template, rest=True))
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=CI Input QA', '-c', 'user.email=input@example.invalid',
                  'commit', '-m', 'CI variable expansion fixture [ci skip]', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        protected_branch = branch + '-protected'
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  *(f'HEAD:refs/heads/{ref}' for ref in (branch, protected_branch)),
                  cwd=work, credentials=smoke.auth(actor, token))
        for ref in (branch, protected_branch):
            deadline = time.monotonic() + 20
            while True:
                status, row = api(base, token, scope + '/repository/branches/' + ref)
                if status == 200:
                    assert row['commit']['id'] == sha
                    break
                assert status == 404 and time.monotonic() < deadline
                time.sleep(.25)
        call(scope + '/protected_branches', 'POST', {
            'name': protected_branch, 'push_access_level': 40, 'merge_access_level': 40,
        }, 201)

        def lint(template, ref=branch):
            deadline = time.monotonic() + 25
            while True:
                response = call(scope + '/ci/lint', 'POST', {
                    'content': configuration(template), 'ref': f'refs/heads/{ref}',
                    'dry_run': True, 'include_jobs': True,
                })
                if response['errors'] != ['Reference not found'] or time.monotonic() >= deadline:
                    return response
                time.sleep(.5)

        def result(value):
            assert value['valid'] and not value['errors'], value['errors']
            job, = value['jobs']
            return job['script'][0]

        assert result(lint(template)) == r'set -- project/project/project/\$FORGE_INTERPOLATION/\%FORGE_ABSENT\%'
        assert result(lint('$CI_PROJECT_NAME')) == 'set -- ' + project['path']
        forbidden = lint('$FORGE_MASKED')
        assert not forbidden['valid'] and any('masked variables cannot be expanded' in message
                                               for message in forbidden['errors'])
        assert masked not in json.dumps(forbidden)
        ordinary = lint('$FORGE_PROTECTED')
        assert result(ordinary) == r'set -- \$FORGE_PROTECTED'
        assert protected not in json.dumps(ordinary)
        assert result(lint('$FORGE_PROTECTED', protected_branch)) == 'set -- ' + protected

        created = call(scope + '/pipeline', 'POST', {
            'ref': f'refs/heads/{branch}',
            'variables': [{'key': 'FORGE_INTERPOLATION', 'value': 'override'}],
        }, 201)
        assert created['source'] == 'api' and created['sha'] == sha
        assert run_job(root, env, base, token, project['id'], branch, branch, runner,
                       {'check'}, trace_marker=MARKER, pipeline_source='api')
        states = call(scope + '/pipelines?' + urlencode({'ref': branch, 'source': 'api'}))
        assert len(states) == 1 and states[0]['id'] == created['id']
    return {
        'shell_braced_and_percent_references_expand_once': True,
        'unknown_references_stay_literal_and_predefined_project_name_expands': True,
        'masked_reference_fails_without_disclosing_value': True,
        'protected_value_only_expands_on_a_protected_ref': True,
        'official_runner_executes_with_rest_variable_override': True,
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE, with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', required=True, type=Path)
    parser.add_argument('--runner', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-input-expand-vars-') as (root, env, base, actor, token):
        report = exercise(root, env, base, actor, token, args.runner.resolve())
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: CE interpolation variables, masked and protected checks, and official Runner')
