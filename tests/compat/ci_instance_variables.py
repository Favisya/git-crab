"""Compare instance CI variable permissions, includes, and jobs with stock CE."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

VARIABLES = '/admin/ci/variables'
MARKER = 'instance-ci-variable-verified'


def exercise(root, env, base, actor, token, admin, runner):
    suffix = uuid4().hex[:10]
    label = 'instance-ci-' + suffix
    variant = 'QA_VARIANT_' + suffix.upper()
    protected = 'QA_PROTECTED_' + suffix.upper()
    file = 'QA_FILE_' + suffix.upper()
    file_content = 'fixture-line\n' * 850

    def call(path, method='GET', data=None, expected=200, credential=token):
        code, value = api(base, credential, path, method, data)
        assert code == expected, (method, path, code, expected)
        return value

    def variable(path='', method='GET', data=None, expected=200):
        return call(VARIABLES + path, method, data, expected, admin)

    with ExitStack() as cleanup:
        fields = {'key': variant, 'value': 'unused'}
        for method, path, payload in [('GET', '', None), ('POST', '', fields),
                                      ('GET', '/' + variant, None),
                                      ('PUT', '/' + variant, {'value': 'denied'}),
                                      ('DELETE', '/' + variant, None)]:
            call(VARIABLES + path, method, payload, 403)
        call(VARIABLES, expected=401, credential='')
        variable('/' + variant, expected=404)
        entity = variable(method='POST', data=fields, expected=201)
        cleanup.callback(variable, '/' + variant, 'DELETE', expected=204)
        assert entity == {'key': variant, 'value': 'unused', 'variable_type': 'env_var',
                          'masked': False, 'hidden': False, 'protected': False, 'raw': False,
                          'description': None}, entity
        updated = variable('/' + variant, 'PUT', {'key': variant + '_IGNORED', 'value': 'instance'})
        assert updated['key'] == variant and updated['value'] == 'instance'
        assert variable('/' + variant)['value'] == 'instance'
        assert any(row['key'] == variant for row in variable('?per_page=100'))
        variable(method='POST', data=fields, expected=400)
        variable('/' + variant, 'PUT', {'value': 'v' * 10_001}, 400)
        for key, data in [
            (protected, {'value': 'protected-synthetic', 'protected': True}),
            (file, {'value': file_content, 'variable_type': 'file'}),
        ]:
            variable(method='POST', data={'key': key, **data}, expected=201)
            cleanup.callback(variable, '/' + key, 'DELETE', expected=204)
        assert variable('/' + file)['value'] == file_content

        project = call('/projects', 'POST', {
            'name': label, 'visibility': 'private', 'initialize_with_readme': True,
            'default_branch': 'main', 'auto_devops_enabled': False,
        }, 201)
        path = f"/projects/{project['id']}"
        cleanup.callback(call, path, 'DELETE', expected=202)
        ordinary, restricted = label + '-ordinary', label + '-protected'
        call(path + '/protected_branches', 'POST', {'name': restricted + '*',
             'push_access_level': 40, 'merge_access_level': 40}, 201)
        config = f"""default:
  tags: [{label}]
include:
  - local: 'variants/${variant}.yml'
  - local: '/protected.yml'
    rules:
      - if: '${protected} == "protected-synthetic"'
"""
        fixture = root / 'repo'
        smoke.git(env, 'init', '-b', ordinary, fixture)
        (fixture / 'variants').mkdir()
        (fixture / '.gitlab-ci.yml').write_text(config)
        for name in ['instance', 'project']:
            (fixture / 'variants' / f'{name}.yml').write_text(f"""{name}_job:
  script:
    - test "${variant}" = {name}
    - test -f "${file}"
    - test "$(wc -l < "${file}")" -eq 850
    - echo {MARKER}
""")
        (fixture / 'protected.yml').write_text(f"""protected_job:
  script:
    - test "${protected}" = protected-synthetic
    - echo {MARKER}
""")
        smoke.git(env, 'add', '.', cwd=fixture)
        smoke.git(env, '-c', 'user.name=CI QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Use instance variables in CI configuration', cwd=fixture)
        sha = git(fixture, 'rev-parse', 'HEAD')

        def push(ref):
            smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                      f'HEAD:refs/heads/{ref}', cwd=fixture, credentials=smoke.auth(actor, token))

            def visible():
                code, branch = api(base, token, path + f'/repository/branches/{ref}')
                return code == 200 and branch['commit']['id'] == sha

            wait_for(visible, f'pushed ref {ref} did not become visible')

        def check(ref, source, jobs):
            def ready():
                code, rows = api(base, token, path + f'/pipelines?source={source}&ref={ref}')
                return code == 200 and any(row['sha'] == sha for row in rows)

            wait_for(ready, f'missing {source} pipeline for {ref}')
            run_job(root, env, base, token, project['id'], ref, label, runner, jobs,
                    trace_marker=MARKER.encode(), pipeline_source=source)

        def lint(ref, jobs, include_path):
            result = call(path + '/ci/lint', 'POST', {'content': config, 'ref': ref,
                          'dry_run': True, 'include_jobs': True})
            assert result['valid'] and {job['name'] for job in result['jobs']} == jobs, result
            assert include_path in {entry['location'].lstrip('/') for entry in result['includes']}

        push(ordinary)
        lint(ordinary, {'instance_job'}, 'variants/instance.yml')
        check(ordinary, 'push', {'instance_job'})
        push(restricted)
        lint(restricted, {'protected_job', 'instance_job'}, 'variants/instance.yml')
        check(restricted, 'push', {'protected_job', 'instance_job'})
        call(path + '/variables', 'POST', {'key': variant, 'value': 'project'}, 201)
        lint(ordinary, {'project_job'}, 'variants/project.yml')
        assert call(path + '/pipeline', 'POST', {'ref': ordinary}, 201)['sha'] == sha
        check(ordinary, 'api', {'project_job'})
    for key in [variant, file, protected]:
        variable('/' + key, expected=404)
    return {
        'only_instance_admin_can_manage_variables': True,
        'instance_variable_crud_and_duplicate_key_validation': True,
        'instance_variables_available_to_ci_lint_and_official_runner': True,
        'protected_variable_selects_include_on_protected_ref_only': True,
        'project_variable_overrides_instance_for_include_and_runtime': True,
        'file_variable_above_env_limit_reaches_runner_as_file': True,
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable CE using QA_USERNAME, QA_TOKEN and QA_ADMIN_TOKEN')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-instance-variables-') as (root, env, base, actor, token):
        if args.base:
            admin = env['QA_ADMIN_TOKEN']
        else:
            admin = smoke.run(smoke.BINARY, 'create-user', 'instance-admin', env=env).stdout.decode().strip()
            smoke.run(smoke.BINARY, 'grant-instance-admin', 'instance-admin', env=env)
        report = exercise(root, env, base, actor, token, admin, args.runner.resolve())
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: instance CI variables and protected configuration with official Runner')
