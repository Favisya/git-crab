"""Compare inherited instance and group variables in child pipelines with stock CE."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import re
from urllib.parse import urlencode
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

MARKER = b'child-scoped-variables-verified'


def exercise(root, env, base, actor, token, admin, args):
    nonce = uuid4().hex[:10]
    name = 'qa-child-scopes-' + nonce
    instance = '/admin/ci/variables'
    entry, fragment, protected = [f'QA_{field}_{nonce.upper()}'
                                  for field in ('ENTRY', 'FRAGMENT', 'PROTECTED')]

    def call(path, method='GET', data=None, expected=200, credential=token):
        code, result = api(base, credential, path, method, data)
        assert code == expected, (method, path, code, expected)
        return result

    with ExitStack() as cleanup:
        def variable(path, key, value, credential=token, **attributes):
            call(path, 'POST', {'key': key, 'value': value, **attributes}, 201, credential)
            cleanup.callback(call, f'{path}/{key}', 'DELETE', expected=204, credential=credential)

        if args.base:
            parent = call(f'/groups/{args.group_id}')
            assert parent['visibility'] == 'private' and parent['parent_id'] is None
            assert re.fullmatch(r'qa-child-scopes-[a-f0-9]{10}', parent['full_path'])
        else:
            parent = call('/groups', 'POST', {'name': name, 'path': name, 'visibility': 'private'}, 201)
        group = call('/groups', 'POST', {'name': name + '-inner', 'path': name + '-inner',
                     'parent_id': parent['id'], 'visibility': 'private'}, 201)
        if args.base:
            cleanup.callback(call, f"/groups/{group['id']}", 'DELETE', expected=202)
        project = call('/projects', 'POST', {'name': name, 'namespace_id': group['id'],
                       'initialize_with_readme': True, 'default_branch': 'main',
                       'ci_pipeline_variables_minimum_override_role': 'maintainer',
                       'visibility': 'private', 'auto_devops_enabled': False}, 201)
        path = f"/projects/{project['id']}"
        cleanup.callback(call, path, 'DELETE', expected=202)
        variable(instance, entry, 'missing-instance', admin)
        variable(instance, fragment, 'instance', admin)
        variable(instance, protected, 'protected-value', admin, protected=True)
        variable(f"/groups/{parent['id']}/variables", entry, 'missing-outer')
        variable(f"/groups/{group['id']}/variables", entry, 'group')

        work = root / 'repo'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / 'ci').mkdir()
        selector = 'CHILD_ENTRY' if args.bridge_alias else entry
        bridge_vars = f'  variables: {{CHILD_ENTRY: "${entry}"}}\n' if args.bridge_alias else ''
        (work / '.gitlab-ci.yml').write_text(f"""trigger_child:
{bridge_vars}  trigger:
    include:
      - local: 'ci/${selector}.yml'
""")
        (work / 'ci/instance.yml').write_text('.instance:\n  variables: {CHILD_FRAGMENT: instance-file}\n')
        for case, expected, secret in [('group', 'group', ''),
                                       ('project', 'project', 'protected-value'),
                                       ('pipeline', 'project', '')]:
            (work / f'ci/{case}.yml').write_text(f"""include: {{local: 'ci/${fragment}.yml'}}
{case}_child:
  extends: .instance
  tags: [{name}-{case}]
  script:
    - test "$CI_PIPELINE_SOURCE" = parent_pipeline
    - test "$CHILD_FRAGMENT" = instance-file
    - test "${entry}" = {expected}
    - test "${{{protected}:-}}" = "{secret}"
    - echo {MARKER.decode()}
""")
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=CI QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Test scoped variables in child configuration', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')

        def verify(case):
            ref = name + '-' + case
            if case == 'project':
                call(path + '/protected_branches', 'POST', {'name': ref + '*',
                     'push_access_level': 40, 'merge_access_level': 40}, 201)
            options = ['-o', 'ci.skip'] if case == 'pipeline' else []
            smoke.git(env, 'push', *options, base + '/' + project['path_with_namespace'] + '.git',
                      f'HEAD:refs/heads/{ref}', credentials=smoke.auth(actor, token), cwd=work)
            if case == 'pipeline':
                def visible():
                    code, branch = api(base, token, path + f'/repository/branches/{ref}')
                    return code == 200 and branch['commit']['id'] == sha

                wait_for(visible, f'{ref} did not become visible')
                parent_pipeline = call(path + '/pipeline', 'POST',
                                       {'ref': ref, 'variables': [{'key': entry, 'value': 'pipeline'}]}, 201)
            else:
                query = urlencode({'ref': ref, 'source': 'push', 'sha': sha})
                parent_pipeline, = wait_for(lambda: call(path + '/pipelines?' + query),
                                            'parent pipeline is missing')

            def downstream():
                bridges = call(path + f"/pipelines/{parent_pipeline['id']}/bridges")
                if not bridges:
                    return None
                bridge, = bridges
                assert bridge['status'] != 'failed', bridge.get('failure_reason')
                return bridge['downstream_pipeline']

            child = wait_for(downstream, 'child pipeline did not become available')
            assert (child['source'], child['sha'], child['ref']) == ('parent_pipeline', sha, ref)
            assert run_job(root, env, base, token, project['id'], ref, ref, args.runner,
                           {case + '_child'}, trace_marker=MARKER, pipeline_source='parent_pipeline')

        verify('group')
        variable(path + '/variables', entry, 'project')
        verify('project')
        if args.bridge_alias:
            verify('pipeline')
    return {
        'nearest_group_overrides_parent_group_and_instance': True,
        'project_overrides_group_and_instance': True,
        'instance_variable_resolves_nested_child_include': True,
        'protected_instance_variable_reaches_only_protected_child_job': True,
        'bridge_alias_expands_inherited_variable_before_child_include': args.bridge_alias,
        'parent_override_expands_alias_when_pipeline_forwarding_is_disabled': args.bridge_alias,
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable CE using QA_USERNAME, QA_TOKEN and QA_ADMIN_TOKEN')
    parser.add_argument('--group-id', type=int, help='Disposable private top-level qa-child-scopes group on CE')
    parser.add_argument('--bridge-alias', action='store_true', help='Resolve the entry through a forwarded YAML alias')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.base and not args.group_id:
        parser.error('provide a disposable private CE group with --group-id')
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-child-scoped-vars-') as (root, env, base, actor, token):
        if args.base:
            admin = env['QA_ADMIN_TOKEN']
        else:
            admin = smoke.run(smoke.BINARY, 'create-user', 'instance-admin', env=env).stdout.decode().strip()
            smoke.run(smoke.BINARY, 'grant-instance-admin', 'instance-admin', env=env)
        report = exercise(root, env, base, actor, token, admin, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: scoped CI variables in child includes and official Runner jobs')
