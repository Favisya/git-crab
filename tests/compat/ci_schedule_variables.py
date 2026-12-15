"""Compare schedule variables and their Runner behavior against stock GitLab CE."""
import argparse
import json
from pathlib import Path
import subprocess
import time
from urllib.parse import quote
from uuid import uuid4

from ci_rules import run_job
from run import HERE, PIN, api, git, disposable_server, smoke


def exercise(root, env, base, username, token, args):
    label = 'schedule-vars-' + uuid4().hex[:8]
    policy = 'ci_pipeline_variables_minimum_override_role'

    def call(path, method='GET', body=None, expected=200, credential=token):
        status, data = api(base, credential, path, method, body)
        assert status == expected, (method, path, status, expected)
        return data

    if args.project:
        project = call('/projects/' + quote(args.project, safe=''))
    else:
        project = call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                            'initialize_with_readme': True}, 201)
    assert project['visibility'] == 'private'
    scope = f"/projects/{project['id']}"
    schedules = scope + '/pipeline_schedules'
    branch_api = scope + '/repository/branches/' + label
    peer = (env['QA_PEER_TOKEN'] if args.base else
            smoke.run(smoke.BINARY, 'create-user', 'schedule-peer', env=env).stdout.decode().strip())
    peer_id = call('/user', credential=peer)['id']
    member = scope + f'/members/{peer_id}'
    call(member, expected=404)
    schedule = None
    added = False
    original_policy = project[policy]

    try:
        call(scope, 'PUT', {policy: 'maintainer'})
        call(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 30}, 201)
        added = True
        work = root / 'client'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(f'''
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "schedule"'
scheduled:
  rules:
    - if: '$QA_SCHEDULE_TEXT == "selected"'
  tags: [{label}]
  script:
    - test "$QA_SCHEDULE_TEXT" = "after queue"
    - test "$(cat "$QA_SCHEDULE_FILE")" = "file fixture"
    - echo workflow-rule-variable-verified
''')
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Schedule QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Schedule variables fixture', cwd=work)
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + label,
                  cwd=work, credentials=smoke.auth(username, token))
        for _ in range(80):
            if api(base, token, branch_api)[0] == 200:
                break
            time.sleep(.25)
        else:
            raise AssertionError('pushed branch did not become visible')
        entry = call(schedules, 'POST', {'description': label, 'ref': 'refs/heads/' + label,
                                         'cron': '0 8 * * *'}, expected=201)
        schedule = schedules + f"/{entry['id']}"
        variables = schedule + '/variables'
        text = {'key': 'QA_SCHEDULE_TEXT', 'value': 'selected'}
        file = {'key': 'QA_SCHEDULE_FILE', 'value': 'file fixture', 'variable_type': 'file'}
        text_path = variables + '/' + text['key']
        file_path = variables + '/' + file['key']
        created = call(variables, 'POST', text, expected=201)
        uploaded = call(variables, 'POST', file, expected=201)
        assert created['variable_type'] == 'env_var' and uploaded['variable_type'] == 'file'
        assert call(text_path) == created and call(file_path) == uploaded
        assert [row['key'] for row in call(schedule)['variables']] == [text['key'], file['key']]
        call(variables, 'POST', text, expected=400)
        assert 'variables' not in call(schedule, credential=peer)
        call(text_path, expected=403, credential=peer)
        call(text_path, 'PUT', {'value': 'forbidden fixture'}, expected=403, credential=peer)
        call(text_path, 'DELETE', expected=403, credential=peer)
        assert call(text_path) == created

        call(schedule + '/play', 'POST', expected=201)
        for _ in range(160):
            runs = call(schedule + '/pipelines')
            if runs:
                jobs = call(scope + f"/pipelines/{runs[0]['id']}/jobs")
                if jobs:
                    assert len(runs) == 1 and {job['name'] for job in jobs} == {'scheduled'}
                    break
            time.sleep(.25)
        else:
            raise AssertionError('schedule variables did not select a job')
        edited = call(text_path, 'PUT', {'value': 'after queue'})
        assert edited['value'] == 'after queue'
        assert run_job(root, env, base, token, project['id'], label, label, args.runner, {'scheduled'})
        removed = call(file_path, 'DELETE', expected=202)
        assert removed == uploaded
        call(file_path, expected=404)

        schema = 'pipeline_schedule_variable.json'
        cases = [{'route': 'schedule-variable', 'schema': schema, 'http': 200, 'body': value}
                 for value in (created, uploaded, edited, removed)]
        result = subprocess.run([env.get('RUBY', 'ruby'), HERE/'schemas.rb', args.upstream/'spec/fixtures/api/schemas'],
                                env=env, input=json.dumps(cases), text=True, capture_output=True, check=True)
        checks = json.loads(result.stdout)
        assert len(checks) == len(cases) and all(not row['errors'] for row in checks), checks
        report = {'crud_and_duplicate_rejection': True, 'developer_cannot_read_or_change_owner_variables': True,
                  'variables_select_job_at_creation': True, 'runner_uses_current_text_and_file': True,
                  'unchanged_ce_variable_schema': len(checks)}
        if not args.base:
            stored = smoke.run('psql', '-XqAt', env['DATABASE_URL'], '-c',
                               "SELECT encrypted_value = convert_to('after queue','UTF8')"
                               f" FROM ci_pipeline_schedule_variables WHERE schedule_id={int(entry['id'])}",
                               env=env).stdout.strip()
            assert stored == b'f', stored
            report['value_encrypted_at_rest'] = True
        return report
    finally:
        if schedule:
            call(schedule, 'DELETE', expected=204)
        api(base, token, branch_api, 'DELETE')
        if added:
            call(member, 'DELETE', expected=204)
        call(scope, 'PUT', {policy: original_policy})


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--project', help='Disposable private CE fixture')
    parser.add_argument('--runner', required=True, type=Path)
    parser.add_argument('--upstream', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    if args.base and not args.project:
        parser.error('provide a disposable private CE project')
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert not git(args.upstream, 'diff', 'HEAD', '--', 'spec/fixtures/api/schemas/pipeline_schedule_variable.json')
    with disposable_server(args.base, prefix='forge-schedule-vars-') as (root, env, base, username, token):
        report = exercise(root, env, base, username, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: schedule variables, roles, original schema, and official GitLab Runner')
