"""Compare the unchanged schedule table query and fragment on CE and Forge."""
import argparse
import base64
import json
from pathlib import Path
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

JS = Path('app/assets/javascripts')
TABLE = JS / 'ci/pipeline_schedules/graphql/queries/get_pipeline_schedules.query.graphql'
FRAGMENT = JS / 'graphql_shared/fragments/page_info.fragment.graphql'


def exercise(args, root, env, base, owner, token):
    label = 'schedule-table-' + uuid4().hex[:8]
    peer = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'schedule-table-peer', env=env).stdout.decode().strip()
    document = '\n'.join((args.upstream / path).read_text() for path in (TABLE, FRAGMENT))

    def rest(path, method='GET', data=None, status=200, credential=token):
        seen, body = api(base, credential, path, method, data)
        assert seen == status, (method, path, seen, status)
        return body

    project = rest('/projects', 'POST', {'name': label, 'visibility': 'private', 'auto_devops_enabled': False}, 201)
    path, scope = project['path_with_namespace'], f"/projects/{project['id']}"

    def graphql(credential=token, **parameters):
        req = Request(base + '/api/graphql', method='POST',
                      headers={'PRIVATE-TOKEN': credential, 'Content-Type': 'application/json'},
                      data=json.dumps({'query': document, 'variables': {'projectPath': path} | parameters}).encode())
        with urlopen(req, timeout=30) as response:
            assert response.status == 200
            if not args.base:
                assert response.headers.get('Cache-Control') == 'no-store'
            result = json.load(response)
        assert set(result) == {'data'}, result
        return result['data']

    def table(credential=token, **parameters):
        return graphql(credential, **parameters)['project']['pipelineSchedules']

    def create(description, ref, active=True, hour=13, status=201):
        return rest(scope + '/pipeline_schedules', 'POST', {
            'description': description, 'ref': ref, 'cron': f'15 {hour} 1 1 *',
            'cron_timezone': 'America/New_York', 'active': active,
            'inputs': [{'name': 'marker', 'value': 'fixture-input'}],
        }, status)

    try:
        owner_user, peer_user = rest('/user'), rest('/user', credential=peer)
        assert graphql(peer)['project'] is None
        assert graphql()['currentUser'] == {'id': f"gid://gitlab/User/{owner_user['id']}", 'username': owner}
        rest(scope + '/members', 'POST', {'user_id': peer_user['id'], 'access_level': 20}, 201)
        work = root / 'repo'
        smoke.git(env, 'init', '-b', label, work)
        marker = b'original-schedule-table-runner-verified'
        (work / '.gitlab-ci.yml').write_text(f"""spec:
  inputs:
    marker:
      type: string
---
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "schedule"'
table_job:
  tags: ['{label}']
  script:
    - 'test "$[[ inputs.marker ]]" = fixture-input'
    - 'echo {marker.decode()}'
""")
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Schedule Table QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Add scheduled test job', cwd=work)
        remote = base + '/' + path + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + label, cwd=work, credentials=smoke.auth(owner, token))
        wait_for(lambda: api(base, token, scope + '/repository/branches/' + label)[0] == 200, 'branch missing')
        rest(scope + '/repository/tags', 'POST', {'tag_name': 'scheduled-tag', 'ref': label}, 201)
        zulu = create('Zulu', 'refs/heads/' + label, hour=14)
        create('Alpha', 'refs/heads/' + label, active=False)
        beta = create('Beta', 'refs/tags/scheduled-tag')
        schedule_path = scope + f"/pipeline_schedules/{zulu['id']}"
        rest(schedule_path + '/variables', 'POST', {'key': 'QA_TABLE', 'value': 'fixture-var'}, 201)
        rest(schedule_path + '/play', 'POST', status=201)
        wait_for(lambda: bool(rest(schedule_path + '/pipelines')), 'no scheduled pipeline')
        run_job(root, env, base, token, project['id'], label, label, args.runner, {'table_job'},
                trace_marker=marker, pipeline_source='schedule')
        pipeline, = rest(schedule_path + '/pipelines')
        wait_for(lambda: rest(scope + f"/pipelines/{pipeline['id']}")['status'] == 'success',
                 'completed Runner job did not update pipeline')

        result = graphql(first=2, sortValue='DESCRIPTION_ASC')['project']
        assert result['projectPlanLimits']['ciPipelineSchedules'] == 10
        first = result['pipelineSchedules']
        assert first['count'] == 3 and [row['description'] for row in first['nodes']] == ['Alpha', 'Beta']
        assert first['pageInfo']['hasNextPage'] and not first['pageInfo']['hasPreviousPage']
        cursor = first['pageInfo']['endCursor']
        cursor_fields = json.loads(base64.urlsafe_b64decode(cursor + '=' * (-len(cursor) % 4)))
        assert cursor_fields == {'description': 'Beta', 'id': str(beta['id'])}
        last = table(first=2, nextPageCursor=cursor, sortValue='DESCRIPTION_ASC')
        assert last['count'] == 3 and [row['description'] for row in last['nodes']] == ['Zulu']
        previous = table(last=2, prevPageCursor=last['pageInfo']['startCursor'], sortValue='DESCRIPTION_ASC')
        assert [row['description'] for row in previous['nodes']] == ['Alpha', 'Beta']
        active = table(status='ACTIVE')
        assert active['count'] == 2 and [row['description'] for row in active['nodes']] == ['Beta', 'Zulu']
        tagged = table(ids=[str(beta['id'])])['nodes']
        assert len(tagged) == 1 and tagged[0]['forTag'] and tagged[0]['ref'] == 'scheduled-tag'
        assert tagged[0]['refPath'] == '/' + path + '/-/commits/scheduled-tag'
        chronological = table(first=1, sortValue='NEXT_RUN_AT_DESC')
        assert [row['description'] for row in chronological['nodes']] == ['Zulu']
        time_cursor = chronological['pageInfo']['endCursor']
        time_fields = json.loads(base64.urlsafe_b64decode(time_cursor + '=' * (-len(time_cursor) % 4)))
        server_time = zulu['next_run_at'].split('.', 1)[0].replace('T', ' ')
        assert time_fields == {'next_run_at': server_time + '.000000000 +0000', 'id': str(zulu['id'])}, time_fields
        next_time = table(first=2, nextPageCursor=time_cursor, sortValue='NEXT_RUN_AT_DESC')
        assert {row['description'] for row in next_time['nodes']} == {'Beta', 'Alpha'}

        row, = last['nodes']
        assert row['id'] == f"gid://gitlab/Ci::PipelineSchedule/{zulu['id']}"
        assert row['owner']['id'] == f"gid://gitlab/User/{owner_user['id']}" and row['owner']['webPath'] == '/' + owner
        assert row['editPath'] == '/' + path + f"/-/pipeline_schedules/{zulu['id']}/edit"
        assert row['nextRunAt'] == row['realNextRun'] == zulu['next_run_at'].replace('.000Z', 'Z')
        assert row['inputs']['nodes'] == [{'name': 'marker', 'value': 'fixture-input'}]
        assert [(item['key'], item['value'], item['variableType']) for item in row['variables']['nodes']] == [
            ('QA_TABLE', 'fixture-var', 'ENV_VAR')]
        assert all(row['userPermissions'].values())
        visible = graphql(peer, ids=[str(zulu['id'])])['project']
        assert visible['projectPlanLimits']['ciPipelineSchedules'] is None
        read_only, = visible['pipelineSchedules']['nodes']
        assert read_only['inputs'] is None and read_only['variables'] is None and read_only['editPath'] is None
        assert not any(read_only['userPermissions'].values())
        finished = row['lastPipeline']
        assert finished['id'] == f"gid://gitlab/Ci::Pipeline/{pipeline['id']}"
        status = finished['detailedStatus']
        assert status['group'] == 'success' and status['icon'] == 'status_success', status
        assert status['label'] == 'passed' and status['text'] == 'Passed', status
        assert status['id'] == f"success-{pipeline['id']}-{pipeline['id']}", status
        assert status['detailsPath'] == '/' + path + f"/-/pipelines/{pipeline['id']}", status
        assert row['owner']['avatarUrl']
        if not args.base:
            assert row['owner']['avatarUrl'] == f"/api/v4/users/{owner_user['id']}/avatar"
            with urlopen(base + row['owner']['avatarUrl'], timeout=30) as avatar:
                assert avatar.status == 200 and avatar.headers.get_content_type() == 'image/svg+xml'

        rest(scope + '/archive', 'POST', status=201)
        try:
            archived = graphql(ids=[str(zulu['id'])])['project']
            assert archived['projectPlanLimits']['ciPipelineSchedules'] is None
            archived_row, = archived['pipelineSchedules']['nodes']
            assert archived_row['active'] and not any(archived_row['userPermissions'].values())
            assert archived_row['editPath'] is None and archived_row['inputs'] is None and archived_row['variables'] is None
        finally:
            rest(scope + '/unarchive', 'POST', status=201)
        restored = graphql(ids=[str(zulu['id'])])['project']
        assert restored['projectPlanLimits']['ciPipelineSchedules'] == 10
        resumed, = restored['pipelineSchedules']['nodes']
        assert resumed['userPermissions'] == row['userPermissions'] and resumed['variables'] == row['variables']

        for index in range(7):
            create(f'Limit fixture {index}', label)
        create('Above the plan limit', label, status=400)
        assert table()['count'] == 10
        return {'unchanged_ce_table_query_and_fragment': True,
                'description_and_datetime_keyset_pages_filter_sort_and_count': True,
                'tag_ref_path_and_read_only_actions_match': True,
                'archived_schedule_retains_activity_and_hides_create_actions_inputs_and_variables': True,
                'reporter_cannot_read_inputs_or_variables': True,
                'completed_official_runner_pipeline_visible_in_table': True,
                'default_project_limit_enforced': True,
                'last_pipeline_links_to_details': True,
                'after_page_has_previous': last['pageInfo']['hasPreviousPage'],
                'before_page_has_next': previous['pageInfo']['hasNextPage'],
                'owner_avatar_present': True}
    finally:
        rest(scope, 'DELETE', status=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with owner and peer credentials')
    for name in ('upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    git(args.upstream, 'diff', '--quiet', 'HEAD', '--', TABLE, FRAGMENT)
    with disposable_server(args.base, prefix='schedule-table-') as (root, env, base, owner, token):
        report = exercise(args, root, env, base, owner, token)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
