"""Run root pipeline inputs through stock CE and Forge with the official Runner."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
from datetime import datetime, timezone
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_rules import run_job
from run import PIN, git, server, smoke

MARKER = b'root-pipeline-inputs-verified'


def request(base, token, path, method='GET', data=None, form=False):
    headers = {'PRIVATE-TOKEN': token}
    body = None
    if data is not None:
        headers['Content-Type'] = (
            'application/x-www-form-urlencoded' if form else 'application/json'
        )
        body = (urlencode(data) if form else json.dumps(data)).encode()
    req = Request(base + '/api/v4' + path, method=method, headers=headers, data=body)
    try:
        response = urlopen(req, timeout=30)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        return response.status, raw.decode()


def exercise(root, env, base, actor, token, runner, peer_token=None, ce_container=None,
             forge_database=None):
    nonce = uuid4().hex[:10]
    label = 'root-inputs-' + nonce
    refs = {kind: f'{label}-{kind}' for kind in ('api', 'form', 'schedule')}

    def call(path, method='GET', data=None, status=200, form=False, credential=token):
        code, body = request(base, credential, path, method, data, form)
        assert code == status, (method, path, code, status, body[:400])
        return json.loads(body) if body and body[0] in '[{' else body

    with ExitStack() as cleanup:
        project = call('/projects', 'POST', {
            'name': label, 'visibility': 'private', 'default_branch': 'main',
            'initialize_with_readme': True, 'auto_devops_enabled': False,
        }, 201)
        scope = f"/projects/{project['id']}"
        cleanup.callback(call, scope, 'DELETE', status=202)
        if peer_token:
            peer = call('/user', credential=peer_token)
            call(scope + '/members', 'POST', {'user_id': peer['id'], 'access_level': 30}, 201)

        work = root / 'fixture'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(f"""\
spec:
  inputs:
    profile:
      options: [api, form, schedule]
    limit:
      type: number
      default: 3
    soft:
      type: boolean
      default: false
    dependencies:
      type: array
      default: [setup]
---
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api" || $CI_PIPELINE_SOURCE == "schedule"'
    - when: never
default:
  tags: ['{label}-$[[ inputs.profile ]]']
setup:
  stage: build
  script:
    - echo {MARKER.decode()}
'$[[ inputs.profile ]]-check':
  allow_failure: '$[[ inputs.soft ]]'
  needs: '$[[ inputs.dependencies ]]'
  script:
    - 'test "$[[ inputs.profile ]]" = "${{CI_COMMIT_REF_NAME##*-}}"'
    - 'case "$CI_PIPELINE_SOURCE" in api) test "$[[ inputs.profile ]]" != schedule ;;
      schedule) test "$[[ inputs.profile ]]" = schedule ;; *) exit 1 ;; esac'
    - 'case "$[[ inputs.profile ]]" in
      api) test "$[[ inputs.limit ]]" = 7 ;;
      form) test "$[[ inputs.limit ]]" = 3 ;;
      schedule) test "$[[ inputs.limit ]]" = 9 ;; esac'
    - test -z "$profile"
    - echo {MARKER.decode()}
""")
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=CI Input QA', '-c', 'user.email=ci-input@example.invalid',
                  'commit', '-m', 'Root pipeline inputs fixture [ci skip]', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  *(f'HEAD:refs/heads/{ref}' for ref in refs.values()),
                  cwd=work, credentials=smoke.auth(actor, token))
        for ref in refs.values():
            deadline = time.monotonic() + 20
            branch = scope + '/repository/branches/' + ref
            while (visible := request(base, token, branch))[0] == 404:
                assert time.monotonic() < deadline, 'pushed ref did not become visible'
                time.sleep(.25)
            assert visible[0] == 200 and json.loads(visible[1])['commit']['id'] == sha

        def pipelines(kind, source):
            return call(scope + '/pipelines?' + urlencode({'ref': refs[kind], 'source': source}))

        invalid = [
            ({}, 'required value has not been provided'),
            ({'profile': 'api', 'unknown': 1}, 'unknown input arguments'),
            ({'profile': 'api', 'limit': 'wrong'}, 'not a number'),
            ({'profile': 'wrong'}, 'list of'),
        ]
        for args, expected in invalid:
            result = call(scope + '/pipeline', 'POST', {'ref': refs['api'], 'inputs': args}, 400)
            assert isinstance(result['message'], dict) and 'base' in result['message'], result
            messages = result['message']['base']
            assert any(expected in message for message in messages), messages
        assert pipelines('api', 'api') == []

        direct = call(scope + '/pipeline', 'POST', {
            'ref': refs['api'],
            'inputs': {'profile': 'api', 'limit': 7, 'soft': True, 'dependencies': ['setup']},
        }, 201)
        encoded = call(scope + '/pipeline', 'POST',
                       {'ref': refs['form'], 'inputs[profile]': 'form'}, 201, form=True)
        for item in (direct, encoded):
            assert item['sha'] == sha and item['source'] == 'api', item

        schedules = scope + '/pipeline_schedules'
        created = call(schedules, 'POST', {
            'description': 'Root input QA', 'ref': refs['schedule'],
            'cron': '0 1 1 1 *', 'active': False,
            'inputs': [
                {'name': 'profile', 'value': 'schedule'},
                {'name': 'limit', 'value': 8},
                {'name': 'soft', 'value': True},
                {'name': 'dependencies', 'value': ['setup']},
            ],
        }, 201)
        schedule = f"{schedules}/{created['id']}"
        cleanup.callback(call, schedule, 'DELETE', status=204)

        def values(row):
            return {entry['name']: entry['value'] for entry in row['inputs']}

        assert 'inputs' not in created
        initial = values(call(schedule))
        assert initial == {
            'profile': 'schedule', 'limit': '8', 'soft': 'true', 'dependencies': ['setup'],
        }, initial
        updated = call(schedule, 'PUT', {
            'inputs': [{'name': 'limit', 'value': 100}, {'name': 'limit', 'value': 9},
                       {'name': 'soft', 'destroy': True}],
        })
        expected = {'profile': 'schedule', 'limit': '9', 'dependencies': ['setup']}
        assert 'inputs' not in updated
        assert values(call(schedule)) == expected
        assert values(next(item for item in call(schedules) if item['id'] == created['id'])) == expected
        if peer_token:
            assert 'inputs' not in call(schedule, credential=peer_token)
            assert all('inputs' not in item for item in call(schedules, credential=peer_token))
            call(schedule, 'PUT', {'inputs': [{'name': 'limit', 'value': 100}]}, 403,
                 credential=peer_token)
            call(scope + f"/members/{peer['id']}", 'PUT', {'access_level': 40})
            assert values(call(schedule, credential=peer_token)) == expected
            call(schedule, 'PUT', {'inputs': [{'name': 'limit', 'value': 100}]}, 403,
                 credential=peer_token)

        call(schedule, 'PUT', {
            'description': 'Must roll back',
            'inputs': [{'name': 'duplicate', 'value': 100}, {'name': 'duplicate', 'value': 101}],
        }, 400)
        call(schedule, 'PUT', {
            'inputs': [{'name': f'extra_{i}', 'value': i} for i in range(19)],
        }, 400)
        unchanged = call(schedule)
        assert unchanged['description'] == 'Root input QA' and values(unchanged) == expected

        call(schedule + '/play', 'POST', status=201)
        deadline = time.monotonic() + 30
        while not (scheduled := pipelines('schedule', 'schedule')):
            assert time.monotonic() < deadline, 'manual schedule play did not create a pipeline'
            time.sleep(.25)
        assert len(scheduled) == 1 and scheduled[0]['sha'] == sha
        assert [item['id'] for item in call(schedule + '/pipelines')] == [scheduled[0]['id']]

        def complete(kind, item, soft):
            jobs = call(scope + f"/pipelines/{item['id']}/jobs")
            actual = {job['name']: job['allow_failure'] for job in jobs}
            assert actual == {'setup': False, f'{kind}-check': soft}, actual
            assert run_job(root, env, base, token, project['id'], refs[kind], f'{label}-{kind}', runner,
                           {'setup', f'{kind}-check'}, trace_marker=MARKER,
                           pipeline_source='schedule' if kind == 'schedule' else 'api')
            assert all(job['status'] == 'success'
                       for job in call(scope + f"/pipelines/{item['id']}/jobs"))

        for kind, item, soft in [('api', direct, True), ('form', encoded, False),
                                 ('schedule', scheduled[0], False)]:
            complete(kind, item, soft)
        report = {
            'rest_pipeline_json_and_urlencoded_inputs': True,
            'invalid_root_inputs_are_rejected_without_creating_a_pipeline': len(invalid),
            'schedule_inputs_create_list_read_update_delete_and_rollback': True,
            'other_developer_cannot_read_or_modify_schedule_inputs': bool(peer_token),
            'maintainer_can_read_but_cannot_modify_owner_inputs': bool(peer_token),
            'manual_schedule_play_uses_updated_inputs_and_rest_history': True,
            'official_runner_successful_jobs': 6,
        }
        if forge_database or ce_container:
            call(schedule, 'PUT', {'active': True})
            number = int(created['id'])
            if ce_container:
                # Only age this newly created private fixture. Call the original scheduled worker
                # for this ID without dispatching any other jobs from the instance.
                script = f"""
entry = Ci::PipelineSchedule.find_by!(id: {number}, project_id: {int(project['id'])})
abort "unexpected schedule fixture" unless entry.active? &&
  entry.project.private? && entry.project.path == {json.dumps(label)} &&
  entry.owner.username == {json.dumps(actor)}
entry.update_column(:next_run_at, 2.seconds.ago)
RunPipelineScheduleWorker.new.perform(entry.id, entry.owner_id, {{'scheduling' => true}})
"""
                subprocess.run(['docker', 'exec', '-i', ce_container, '/opt/gitlab/bin/gitlab-rails',
                                'runner', '-'], input=script, text=True, capture_output=True,
                               check=True, timeout=75)
            else:
                stored = smoke.run('psql', '-XqAt', forge_database, '-c',
                                   "SELECT encrypted_inputs IS NOT NULL AND "
                                   "position(convert_to('schedule','UTF8') in encrypted_inputs)=0 "
                                   f"FROM ci_pipeline_schedules WHERE id={number}",
                                   env=env).stdout.strip()
                assert stored == b't', stored
                report['value_encrypted_at_rest'] = True
                smoke.run('psql', '-XqAt', forge_database, '-c',
                          "UPDATE ci_pipeline_schedules SET next_run_at=now()-interval '2 seconds' "
                          f"WHERE id={number} AND active", env=env)
            deadline = time.monotonic() + 30
            history = call(schedule + '/pipelines')
            while len(history) == 1:
                assert time.monotonic() < deadline, 'due schedule did not create a pipeline'
                time.sleep(.25)
                history = call(schedule + '/pipelines')
            manual, automatic = history
            assert manual['id'] == scheduled[0]['id']
            assert automatic['source'] == 'schedule' and automatic['sha'] == sha
            assert [row['id'] for row in call(schedule + '/pipelines?sort=desc')] == [
                automatic['id'], manual['id'],
            ]
            assert datetime.fromisoformat(call(schedule)['next_run_at']) > datetime.now(timezone.utc)
            complete('schedule', automatic, False)
            assert len(call(schedule + '/pipelines')) == 2
            report['due_schedule_used_inputs_and_advanced_once'] = True
            report['official_runner_successful_jobs'] += 2
        return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ce', type=Path, help='Disposable stock CE, with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--base', help='Stock CE HTTP origin if following the existing QA env convention')
    parser.add_argument('--peer-ce', type=Path, help='Private JSON with peer token for stock CE')
    parser.add_argument('--ce-container', help='Dedicated stock CE container for the timed-worker check')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    env = os.environ.copy()
    base = args.base
    if args.ce:
        credentials = json.loads(args.ce.read_text())
        base = base or credentials['base']
        env.update(QA_USERNAME=credentials['username'], QA_TOKEN=credentials['token'])
    if not base and (args.peer_ce or args.ce_container):
        parser.error('--peer-ce and --ce-container require the stock CE origin')
    with tempfile.TemporaryDirectory(prefix='ci-pipeline-inputs-') as tmp:
        root = Path(tmp)
        with server(root, env, base) as (origin, actor, token):
            if args.peer_ce:
                peer_token = json.loads(args.peer_ce.read_text())['token']
            elif not base:
                peer_token = smoke.run(smoke.BINARY, 'create-user', 'inputs-observer',
                                       env=env).stdout.decode().strip()
            else:
                peer_token = env.get('QA_PEER_TOKEN')
            results = exercise(root, env, origin, actor, token, args.runner.resolve(), peer_token,
                               args.ce_container, None if base else env['DATABASE_URL'])
    args.output.write_text(json.dumps(results, indent=2) + '\n')
    print('PASS: root pipeline inputs via REST and pipeline schedules with official Runner')
