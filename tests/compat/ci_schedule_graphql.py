"""Play, transfer and delete a Runner schedule using unchanged CE GraphQL mutations."""
import argparse
import json
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

DOCUMENT = Path(
    'app/assets/javascripts/ci/pipeline_schedules/graphql/mutations/play_pipeline_schedule.mutation.graphql'
)
DELETE = DOCUMENT.with_name('delete_pipeline_schedule.mutation.graphql')
TAKE_OWNERSHIP = DOCUMENT.with_name('take_ownership.mutation.graphql')
DENIED = "The resource that you are attempting to access does not exist or you don't have permission to perform this action"
THROTTLED = 'You cannot play this scheduled pipeline at the moment. Please wait a minute.'


def exercise(args, root, env, base, owner, token):
    label = 'schedule-graphql-' + uuid4().hex[:8]
    peer = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'schedule-graphql-peer', env=env).stdout.decode().strip()

    def rest(path, method='GET', data=None, status=200, credential=token):
        observed, body = api(base, credential, path, method, data)
        assert observed == status, (method, path, observed, status)
        return body

    def graphql(schedule_id, credential=token, document=DOCUMENT):
        request = Request(base + '/api/graphql', method='POST',
                          headers={'Authorization': 'Bearer ' + credential, 'Content-Type': 'application/json'},
                          data=json.dumps({'query': (args.upstream / document).read_text(), 'variables': {
                              'id': f'gid://gitlab/Ci::PipelineSchedule/{schedule_id}',
                          }}).encode())
        with urlopen(request, timeout=30) as response:
            assert response.status == 200
            return json.load(response)

    entry = rest('/projects', 'POST', {'name': label, 'visibility': 'private',
                                     'initialize_with_readme': True, 'auto_devops_enabled': False}, 201)
    project = f"/projects/{entry['id']}"
    try:
        peer_user = rest('/user', credential=peer)
        work = root / 'repo'
        smoke.git(env, 'init', '-b', label, work)
        marker = b'schedule-graphql-runner-verified'
        (work / '.gitlab-ci.yml').write_text(json.dumps({
            'workflow': {'rules': [{'if': '$CI_PIPELINE_SOURCE == "schedule"'}]},
            'scheduled': {'tags': [label], 'script': [
                'test "$CI_PIPELINE_SOURCE" = schedule', 'test "$QA_FROM_SCHEDULE" = selected',
                f'test "$GITLAB_USER_LOGIN" = "{peer_user["username"]}"',
                f'echo {marker.decode()}',
            ]},
        }))
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Schedule GraphQL QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Add GraphQL schedule fixture', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + entry['path_with_namespace'] + '.git',
                  'HEAD:refs/heads/' + label, cwd=work, credentials=smoke.auth(owner, token))
        wait_for(lambda: api(base, token, project + '/repository/branches/' + label)[0] == 200,
                 'schedule branch was not visible')
        schedule = rest(project + '/pipeline_schedules', 'POST', {
            'description': label, 'ref': 'refs/heads/' + label, 'cron': '0 9 1 1 *', 'cron_timezone': 'UTC',
        }, 201)
        path = project + f"/pipeline_schedules/{schedule['id']}"
        rest(path + '/variables', 'POST', {'key': 'QA_FROM_SCHEDULE', 'value': 'selected'}, 201)
        assert rest(path + '/pipelines') == []

        def refused(response, mutation='pipelineSchedulePlay'):
            assert response['data'] == {mutation: None}, response
            assert [error['message'] for error in response['errors']] == [DENIED], response

        refused(graphql(schedule['id'], peer))
        refused(graphql(schedule['id'], peer, DELETE), 'pipelineScheduleDelete')
        refused(graphql(schedule['id'], peer, TAKE_OWNERSHIP), 'pipelineScheduleTakeOwnership')
        peer_id = peer_user['id']
        rest(project + '/members', 'POST', {'user_id': peer_id, 'access_level': 20}, 201)
        refused(graphql(schedule['id'], peer))
        assert rest(path + '/pipelines') == []

        rest(project + f'/members/{peer_id}', 'PUT', {'access_level': 30})
        refused(graphql(schedule['id'], peer, DELETE), 'pipelineScheduleDelete')
        refused(graphql(schedule['id'], peer, TAKE_OWNERSHIP), 'pipelineScheduleTakeOwnership')
        assert rest(path)['owner']['id'] == schedule['owner']['id']
        protection = project + '/protected_branches'
        rest(protection, 'POST', {'name': label, 'push_access_level': 40, 'merge_access_level': 40}, 201)
        refused(graphql(schedule['id'], peer))
        assert rest(path + '/pipelines') == []
        rest(protection + '/' + label, 'DELETE', status=204)

        accepted = graphql(schedule['id'], peer)
        assert accepted == {'data': {'pipelineSchedulePlay': {'clientMutationId': None, 'errors': []}}}, accepted
        throttled = graphql(schedule['id'], peer)
        assert throttled == {'data': {'pipelineSchedulePlay': {
            'clientMutationId': None, 'errors': [THROTTLED]}}}, throttled
        rest(path + '/play', 'POST', status=429, credential=peer)
        wait_for(lambda: bool(rest(path + '/pipelines')), 'GraphQL play did not start a pipeline')
        run_job(root, env, base, token, entry['id'], label, label, args.runner, {'scheduled'},
                trace_marker=marker, pipeline_source='schedule')
        pipeline, = rest(path + '/pipelines')
        assert pipeline['sha'] == sha, (pipeline['sha'], sha)
        wait_for(lambda: rest(project + f"/pipelines/{pipeline['id']}")['status'] == 'success',
                 'completed Runner job did not update pipeline')
        assert rest(path)['next_run_at'] == schedule['next_run_at']
        rest(project + f'/members/{peer_id}', 'PUT', {'access_level': 40})
        owned = graphql(schedule['id'], peer, TAKE_OWNERSHIP)
        assert owned == {'data': {'pipelineScheduleTakeOwnership': {
            'pipelineSchedule': {'id': f"gid://gitlab/Ci::PipelineSchedule/{schedule['id']}",
                                 'owner': {'id': f'gid://gitlab/User/{peer_id}', 'name': peer_user['name']}},
            'errors': []}}}, owned
        moved = rest(path)
        assert moved['owner']['id'] == peer_id and moved['next_run_at'] == schedule['next_run_at']
        assert any(row['key'] == 'QA_FROM_SCHEDULE' and row['value'] == 'selected'
                   for row in moved['variables'])
        deleted = graphql(schedule['id'], peer, DELETE)
        assert deleted == {'data': {'pipelineScheduleDelete': {
            'clientMutationId': None, 'errors': []}}}, deleted
        rest(path, status=404)
        retained = rest(project + f"/pipelines/{pipeline['id']}")
        assert retained['status'] == 'success' and retained['sha'] == sha and retained['source'] == 'schedule'
        try:
            missing = graphql(schedule['id'])
        except HTTPError as error:
            assert args.base and error.code == 500
            missing_status = error.code
        else:
            refused(missing)
            missing_status = 200
        return {'unchanged_graphql_mutation_runs_schedule': True,
                'official_runner_uses_schedule_source_ref_variable_and_requesting_developer': True,
                'graphql_shares_rest_rate_limit_and_keeps_next_run_intact': True,
                'outsider_and_reporter_have_the_same_denial': True,
                'protected_ref_refuses_developer_play': True,
                'unchanged_ownership_mutation_changes_owner_and_preserves_schedule_data': True,
                'unchanged_delete_mutation_keeps_completed_runner_pipeline': True,
                'outsider_and_nonowner_developer_cannot_transfer_or_delete': True,
                'deleted_schedule_http': missing_status}
    finally:
        rest(project, 'DELETE', status=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with owner and peer credentials')
    for name in ('upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    git(args.upstream, 'diff', '--quiet', 'HEAD', '--', DOCUMENT, DELETE, TAKE_OWNERSHIP)
    with disposable_server(args.base, prefix='schedule-graphql-') as (root, env, base, owner, token):
        report = exercise(args, root, env, base, owner, token)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
