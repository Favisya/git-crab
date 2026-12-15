"""Create and edit a schedule with the original CE GraphQL form mutations and run it."""
import argparse
import json
from pathlib import Path
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from ci_schedule_graphql import DENIED, DOCUMENT as PLAY
from run import PIN, api, git, disposable_server, smoke

CREATE = PLAY.with_name('create_pipeline_schedule.mutation.graphql')
UPDATE = PLAY.with_name('update_pipeline_schedule.mutation.graphql')
VARIABLE_IDS = """
mutation readScheduleVariables($input: PipelineScheduleUpdateInput!) {
  pipelineScheduleUpdate(input: $input) {
    errors
    pipelineSchedule { variables { nodes { id key } } }
  }
}
"""
VARIABLES_DENIED = 'The current user is not authorized to set pipeline schedule variables'
REF_DENIED = 'The current user is not authorized to create the pipeline schedule'


def exercise(args, root, env, base, owner, token):
    label = 'schedule-create-' + uuid4().hex[:8]
    peer = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'schedule-create-peer', env=env).stdout.decode().strip()

    def rest(path, method='GET', data=None, status=200, credential=token):
        code, body = api(base, credential, path, method, data)
        assert code == status, (method, path, code, status)
        return body

    def graphql(document, variables, credential=token):
        request = Request(base + '/api/graphql', method='POST',
                          headers={'Authorization': 'Bearer ' + credential, 'Content-Type': 'application/json'},
                          data=json.dumps({'query': (args.upstream / document).read_text() if isinstance(document, Path) else document,
                                           'variables': variables}).encode())
        with urlopen(request, timeout=30) as response:
            assert response.status == 200
            if not args.base:
                assert response.headers.get('Cache-Control') == 'no-store'
            return json.load(response)

    entry = rest('/projects', 'POST', {'name': label, 'visibility': 'private',
                                     'initialize_with_readme': True, 'auto_devops_enabled': False}, 201)
    project = f"/projects/{entry['id']}"
    schedules = project + '/pipeline_schedules'
    try:
        peer_user = rest('/user', credential=peer)
        work = root / 'repo'
        smoke.git(env, 'init', '-b', label, work)
        marker = b'graphql-created-schedule-runner-verified'
        (work / '.gitlab-ci.yml').write_text(f"""spec:
  inputs:
    chosen:
      type: string
    number:
      type: number
    removed:
      default: default-value
---
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "schedule"'
scheduled:
  tags: ['{label}']
  script:
    - 'test "$CI_PIPELINE_SOURCE" = schedule'
    - 'test "$QA_EDITED_SCHEDULE" = updated'
    - 'test "$(cat "$QA_SCHEDULE_FILE")" = updated-file-body'
    - 'test "$QA_NEW" = added'
    - 'test -z "$QA_REMOVED"'
    - 'test "$[[ inputs.chosen ]]" = edited-graphql'
    - 'test "$[[ inputs.number ]]" = 8'
    - 'test "$[[ inputs.removed ]]" = default-value'
    - 'test "$GITLAB_USER_LOGIN" = "{peer_user["username"]}"'
    - 'echo {marker.decode()}'
""")
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Schedule GraphQL QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Add schedule creation fixture', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + entry['path_with_namespace'] + '.git',
                  'HEAD:refs/heads/' + label, cwd=work, credentials=smoke.auth(owner, token))
        wait_for(lambda: api(base, token, project + '/repository/branches/' + label)[0] == 200,
                 'schedule branch was not visible')
        changes = {'projectPath': entry['path_with_namespace'], 'ref': 'refs/heads/' + label,
                   'description': label, 'cron': '0 9 1 1 *', 'cronTimezone': 'UTC', 'active': False,
                   'clientMutationId': 'create-schedule',
                   'variables': [
                       {'key': 'QA_FROM_SCHEDULE', 'value': 'selected', 'variableType': 'ENV_VAR'},
                       {'key': 'QA_SCHEDULE_FILE', 'value': 'file-body', 'variableType': 'FILE'},
                       {'key': 'QA_REMOVED', 'value': 'remove-me', 'variableType': 'ENV_VAR'},
                   ],
                   'inputs': [{'name': 'chosen', 'value': 'from-graphql'}, {'name': 'number', 'value': 7},
                              {'name': 'removed', 'value': 'remove-me'}]}

        def create(**different):
            return graphql(CREATE, {'input': changes | different}, peer)

        def refused(response):
            assert response['data'] == {'pipelineScheduleCreate': None}, response
            assert [error['message'] for error in response['errors']] == [DENIED], response

        def payload(response, mutation='pipelineScheduleCreate', client_id='create-schedule'):
            assert set(response) == {'data'}, response
            result = response['data'][mutation]
            assert result['clientMutationId'] == client_id, result
            return result['errors']

        refused(create())
        rest(project + '/members', 'POST', {'user_id': peer_user['id'], 'access_level': 20}, 201)
        refused(create())
        rest(project + f"/members/{peer_user['id']}", 'PUT', {'access_level': 30})
        rest(project, 'PUT', {'ci_pipeline_variables_minimum_override_role': 'maintainer'})
        assert payload(create()) == [VARIABLES_DENIED]
        assert rest(schedules) == []
        rest(project, 'PUT', {'ci_pipeline_variables_minimum_override_role': 'developer'})
        protected = project + '/protected_branches'
        rest(protected, 'POST', {'name': label, 'push_access_level': 40, 'merge_access_level': 40}, 201)
        assert payload(create()) == [REF_DENIED]
        rest(protected + '/' + label, 'DELETE', status=204)
        invalid_cron = payload(create(cron='not a cron'))
        duplicate_variables = payload(create(variables=[changes['variables'][0]] * 2))
        assert invalid_cron == ['Cron syntax is invalid']
        assert duplicate_variables == ['Variables have duplicate values (QA_FROM_SCHEDULE)']
        assert rest(schedules) == []
        assert payload(create()) == []
        schedule, = rest(schedules)
        path = schedules + f"/{schedule['id']}"
        detail = rest(path, credential=peer)
        assert detail['description'] == label and detail['active'] is False
        assert detail['owner']['id'] == peer_user['id']
        assert detail['cron'] == changes['cron'] and detail['cron_timezone'] == 'UTC'
        assert {row['name']: str(row['value']) for row in detail['inputs']} == {
            'chosen': 'from-graphql', 'number': '7', 'removed': 'remove-me'}
        assert {row['key']: (row['value'], row['variable_type']) for row in detail['variables']} == {
            'QA_FROM_SCHEDULE': ('selected', 'env_var'), 'QA_SCHEDULE_FILE': ('file-body', 'file'),
            'QA_REMOVED': ('remove-me', 'env_var')}

        gid = f"gid://gitlab/Ci::PipelineSchedule/{schedule['id']}"
        core = {'id': gid, 'clientMutationId': 'update-schedule'}
        projected = graphql(VARIABLE_IDS, {'input': core}, peer)['data']['pipelineScheduleUpdate']
        assert projected['errors'] == []
        variable_ids = {row['key']: row['id'] for row in projected['pipelineSchedule']['variables']['nodes']}
        assert variable_ids.keys() == {'QA_FROM_SCHEDULE', 'QA_SCHEDULE_FILE', 'QA_REMOVED'}

        def edit(fields, credential=peer):
            return graphql(UPDATE, {'input': core | fields}, credential)

        def edit_errors(response):
            return payload(response, 'pipelineScheduleUpdate', 'update-schedule')

        def edit_denied(response):
            assert response['data'] == {'pipelineScheduleUpdate': None}, response
            assert [error['message'] for error in response['errors']] == [DENIED], response

        edit_denied(edit({'description': 'Another user cannot edit'}, token))
        rest(protected, 'POST', {'name': label, 'push_access_level': 40, 'merge_access_level': 40}, 201)
        edit_denied(edit({'description': 'Protected ref cannot be edited'}))
        rest(protected + '/' + label, 'DELETE', status=204)
        first = {'id': variable_ids['QA_FROM_SCHEDULE'], 'key': 'QA_EDITED_SCHEDULE',
                 'value': 'updated', 'variableType': 'ENV_VAR'}
        edit_fields = {
            'description': 'Edited ' + label, 'cron': '15 10 1 1 *', 'cronTimezone': 'America/New_York', 'active': True,
            'inputs': [{'name': 'chosen', 'value': 'edited-graphql'},
                       {'name': 'number', 'value': 8},
                       {'name': 'removed', 'value': 'remove-me', 'destroy': True}],
            'variables': [first,
                          {'id': variable_ids['QA_SCHEDULE_FILE'], 'key': 'QA_SCHEDULE_FILE',
                           'value': 'updated-file-body', 'variableType': 'FILE'},
                          {'id': variable_ids['QA_REMOVED'], 'key': 'QA_REMOVED', 'value': 'remove-me',
                           'variableType': 'ENV_VAR', 'destroy': True},
                          {'key': 'QA_NEW', 'value': 'added', 'variableType': 'ENV_VAR'}],
        }
        rest(project, 'PUT', {'ci_pipeline_variables_minimum_override_role': 'maintainer'})
        assert edit_errors(edit(edit_fields)) == [VARIABLES_DENIED]
        rest(project, 'PUT', {'ci_pipeline_variables_minimum_override_role': 'developer'})
        update_duplicate = edit_errors(edit(edit_fields | {'variables': [
            first, {'key': 'QA_SCHEDULE_FILE', 'value': 'duplicate', 'variableType': 'FILE'}
        ]}))
        assert update_duplicate == ['Variables key has already been taken']
        untouched = rest(path, credential=peer)
        for field in ('description', 'active', 'cron', 'cron_timezone', 'inputs', 'variables'):
            assert untouched[field] == detail[field], field

        assert edit_errors(edit(edit_fields)) == []
        changed = rest(path, credential=peer)
        assert changed['description'] == edit_fields['description'] and changed['active'] is True
        assert changed['cron'] == edit_fields['cron'] and changed['cron_timezone'] == edit_fields['cronTimezone']
        assert {row['name']: str(row['value']) for row in changed['inputs']} == {
            'chosen': 'edited-graphql', 'number': '8'}
        assert {row['key']: (row['value'], row['variable_type']) for row in changed['variables']} == {
            'QA_EDITED_SCHEDULE': ('updated', 'env_var'), 'QA_SCHEDULE_FILE': ('updated-file-body', 'file'),
            'QA_NEW': ('added', 'env_var')}

        result = graphql(PLAY, {'id': gid}, peer)
        assert result == {'data': {'pipelineSchedulePlay': {'clientMutationId': None, 'errors': []}}}, result
        wait_for(lambda: bool(rest(path + '/pipelines')), 'created schedule did not start a pipeline')
        run_job(root, env, base, token, entry['id'], label, label, args.runner, {'scheduled'},
                trace_marker=marker, pipeline_source='schedule')
        pipeline, = rest(path + '/pipelines')
        assert pipeline['sha'] == sha and pipeline['status'] == 'success'
        return {'original_graphql_create_and_play_with_official_runner': True,
                'original_graphql_update_changes_typed_inputs_and_renames_adds_edits_and_deletes_variables': True,
                'nonowner_protected_ref_and_variable_policy_prevent_updates': True,
                'failed_variable_update_rolls_back_all_fields_and_inputs': True,
                'duplicate_variable_update': update_duplicate,
                'reporter_outsider_and_variable_policy_denied': True,
                'protected_ref_denies_developer': True,
                'typed_inputs_env_and_file_variables_delivered': True,
                'invalid_cron_and_duplicate_variables_leave_no_schedule': True,
                'invalid_cron': invalid_cron, 'duplicate_variables': duplicate_variables}
    finally:
        rest(project, 'DELETE', status=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with owner and peer credentials')
    for name in ('upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    git(args.upstream, 'diff', '--quiet', 'HEAD', '--', CREATE, UPDATE, PLAY)
    with disposable_server(args.base, prefix='schedule-graphql-create-') as (root, env, base, owner, token):
        report = exercise(args, root, env, base, owner, token)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
