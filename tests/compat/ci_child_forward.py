"""Compare local child variable forwarding against stock CE with an official Runner."""
import argparse
import json
from pathlib import Path
import time
from urllib.parse import quote
from uuid import uuid4

from ci_rules import run_job
from run import api, disposable_server, smoke


def exercise(root, env, base, username, token, args):
    label = 'ci-forward-' + uuid4().hex[:8]

    def call(path, method='GET', data=None, expected=200):
        code, body = api(base, token, path, method, data)
        assert code == expected, (method, path, code, expected,
                                  body.get('message') if isinstance(body, dict) else None)
        return body

    project = (call('/projects/' + quote(args.project, safe='')) if args.project else
               call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                          'initialize_with_readme': True}, 201))
    assert project['visibility'] == 'private'
    scope = f"/projects/{project['id']}"
    remote = base + '/' + project['path_with_namespace'] + '.git'
    work = root / 'client'
    branches, schedules = [], []
    smoke.git(env, 'init', '-b', 'main', work)

    def wait_for(check, message):
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            if value := check():
                return value
            time.sleep(.25)
        raise AssertionError(message)

    def scenario(name, trigger, expected):
        branch = f'{label}-{name}'
        source = 'schedule' if name == 'schedule' else 'api'
        (work / '.gitlab-ci.yml').write_text(f'''
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "{source}"'
      variables:
        FORWARD_WORKFLOW: workflow
variables:
  FORWARD_KEPT: kept
  FORWARD_DROPPED: dropped
  FORWARD_SHARED: global
bridge:
  variables:
    FORWARD_SHARED: bridge
    FORWARD_BRIDGE: job
{trigger}
''')
        mandatory = expected['FORWARD_SHARED']
        names = {'FORWARD_KEPT', 'FORWARD_DROPPED', 'FORWARD_SHARED', 'FORWARD_BRIDGE',
                 'FORWARD_API', 'FORWARD_WORKFLOW'}
        (work / 'child.yml').write_text(f'''
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "parent_pipeline" && $FORWARD_SHARED == "{mandatory}"'
verify:
  tags: [{branch}]
  script:
''' + ''.join(f'    - test "${key}" = "{value}"\n' for key, value in sorted(expected.items()))
            + ''.join(f'    - test -z "${{{key}+x}}"\n' for key in sorted(names - expected.keys()))
            + '    - echo workflow-rule-variable-verified\n')
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=Forward QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', f'Variable forwarding: {name}', cwd=work)
        sha = smoke.git(env, 'rev-parse', 'HEAD', cwd=work).stdout.decode().strip()
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + branch, cwd=work,
                  credentials=smoke.auth(username, token))
        branches.append(branch)
        if source == 'schedule':
            path = scope + '/pipeline_schedules'
            schedule = call(path, 'POST', {'description': branch, 'ref': f'refs/heads/{branch}',
                                            'cron': '0 0 * * *', 'active': False}, 201)
            path += f"/{schedule['id']}"
            schedules.append(path)
            call(path + '/variables', 'POST',
                 {'key': 'FORWARD_SHARED', 'value': 'schedule'}, 201)
            call(path + '/play', 'POST', expected=201)
            parent = wait_for(lambda: next(iter(call(path + '/pipelines')), None),
                              'schedule did not create a parent')
        else:
            parent = call(scope + '/pipeline', 'POST', {'ref': branch, 'variables': [
                {'key': 'FORWARD_SHARED', 'value': 'api'},
                {'key': 'FORWARD_API', 'value': 'explicit'},
            ]}, 201)

        def downstream():
            bridges = call(scope + f"/pipelines/{parent['id']}/bridges")
            if not bridges:
                return None
            bridge, = bridges
            if bridge['status'] in ('success', 'failed'):
                assert bridge['status'] == 'success', (name, bridge.get('failure_reason'))
                return bridge['downstream_pipeline']
            return None

        child = wait_for(downstream, f'{name} did not create a child')
        assert (child['source'], child['sha'], child['ref']) == ('parent_pipeline', sha, branch)
        entries = call(scope + f"/pipelines/{child['id']}/variables")
        assert {row['key']: row['value'] for row in entries} == expected, (name, entries)
        assert all(row['variable_type'] == 'env_var' and row['raw'] is False for row in entries), entries
        if not args.base and 'FORWARD_API' in expected:
            sealed = smoke.run('psql', '-XqAt', env['DATABASE_URL'], '-c',
                               "SELECT encrypted_value <> convert_to('explicit','UTF8')"
                               f" FROM ci_pipeline_variables WHERE pipeline_id={int(child['id'])}"
                               " AND key='FORWARD_API'", env=env).stdout.strip()
            assert sealed == b't', sealed
        assert run_job(root, env, base, token, project['id'], branch, branch, args.runner,
                       {'verify'}, pipeline_source='parent_pipeline')

    try:
        scenario('defaults', '  trigger:\n    include: child.yml', {
            'FORWARD_KEPT': 'kept', 'FORWARD_DROPPED': 'dropped', 'FORWARD_SHARED': 'bridge',
            'FORWARD_BRIDGE': 'job', 'FORWARD_WORKFLOW': 'workflow',
        })
        scenario('allowlist', '''  inherit:
    variables: [FORWARD_KEPT]
  trigger:
    include: child.yml
    forward:
      pipeline_variables: true''', {
            'FORWARD_KEPT': 'kept', 'FORWARD_BRIDGE': 'job', 'FORWARD_SHARED': 'api',
            'FORWARD_API': 'explicit',
        })
        scenario('no-yaml', '''  trigger:
    include: child.yml
    forward:
      yaml_variables: false
      pipeline_variables: true''', {'FORWARD_SHARED': 'api', 'FORWARD_API': 'explicit'})
        scenario('schedule', '''  inherit:
    variables: false
  trigger:
    include: child.yml
    forward:
      pipeline_variables: true''', {'FORWARD_SHARED': 'schedule', 'FORWARD_BRIDGE': 'job'})
        return {'default_yaml_forwarding_and_api_exclusion': True,
                'inherit_allowlist_keeps_only_selected_globals': True,
                'api_overrides_yaml_and_can_disable_yaml_forwarding': True,
                'schedule_overrides_yaml_with_inherit_disabled': True,
                'child_rules_rest_and_official_runner_agree': True}
    finally:
        for path in schedules:
            call(path, 'DELETE', expected=204)
        for branch in branches:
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
    with disposable_server(args.base, prefix='forge-child-forward-') as (root, env, base, username, token):
        report = exercise(root, env, base, username, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: child bridge variable precedence, rules, REST, and official GitLab Runner')
