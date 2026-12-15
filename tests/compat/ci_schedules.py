"""Check a cron schedule and its real Runner job on CE and Forge."""
import argparse
from datetime import datetime
import json
from pathlib import Path
import time
from urllib.parse import quote
from uuid import uuid4
from zoneinfo import ZoneInfo

from ci_rules import run_job
from run import api, disposable_server, smoke


def exercise(root, env, base, username, token, args):
    label = 'schedule-' + uuid4().hex[:8]

    def call(path, method='GET', body=None, expected=200):
        status, data = api(base, token, path, method, body)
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
    remote = base + '/' + project['path_with_namespace'] + '.git'
    work = root / 'repo'
    smoke.git(env, 'init', '-b', 'main', work)
    (work / '.gitlab-ci.yml').write_text(f'''
workflow:
  rules:
    - if: '$CI_COMMIT_REF_NAME =~ /-filtered$/'
      when: never
    - if: '$CI_PIPELINE_SOURCE == "schedule"'
    - when: never
inspect:
  tags: [{label}]
  script:
    - test "$CI_PIPELINE_SOURCE" = schedule
    - echo workflow-rule-variable-verified
''')
    smoke.git(env, 'add', '.', cwd=work)
    smoke.git(env, '-c', 'user.name=Schedule QA', '-c', 'user.email=ci@example.invalid',
              'commit', '-m', 'Schedule-only pipeline', cwd=work)
    sha = smoke.git(env, 'rev-parse', 'HEAD', cwd=work).stdout.decode().strip()

    smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + label,
              credentials=smoke.auth(username, token), cwd=work)

    def wait_branch(branch):
        deadline = time.monotonic() + 20
        path = scope + '/repository/branches/' + quote(branch, safe='')
        while time.monotonic() < deadline:
            status, _ = api(base, token, path)
            if status == 200:
                return
            time.sleep(.25)
        raise AssertionError(('branch visibility after push', branch, status))

    def wait_runs(path, count):
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            data = call(path + '/pipelines')
            if len(data) == count:
                return data
            time.sleep(.25)
        raise AssertionError(('schedule run count', count, data))

    path = None
    extra_schedules = []
    extra_branches = []
    try:
        wait_branch(label)
        schedule = call(schedules, 'POST', {'description': label, 'ref': label,
                                            'cron': '0 9 * * *', 'cron_timezone': 'Europe/Berlin'}, 201)
        path = schedules + f"/{schedule['id']}"
        assert schedule['active'] and schedule['ref'] == 'refs/heads/' + label, schedule
        due = datetime.fromisoformat(schedule['next_run_at']).astimezone(ZoneInfo('Europe/Berlin'))
        assert (due.hour, due.minute) == (9, 3), schedule
        edited = call(path, 'PUT', {'description': label + ' edited'})
        assert edited['next_run_at'] == schedule['next_run_at']
        assert call(path, 'PUT', {'active': False})['active'] is False
        assert schedule['id'] in {row['id'] for row in call(schedules + '?scope=inactive')}
        schedule = call(path, 'PUT', {'active': True})
        assert schedule['active']

        call(path + '/play', 'POST', expected=201)
        call(path + '/play', 'POST', expected=429)
        latest, = wait_runs(path, 1)
        assert latest['source'] == 'schedule' and latest['sha'] == sha, latest
        assert call(path)['next_run_at'] == schedule['next_run_at']
        assert run_job(root, env, base, token, project['id'], label, label, args.runner, {'inspect'})

        report = {'timezone_and_full_ref': True, 'active_filter_and_update': True,
                  'play_keeps_next_run': True, 'play_rate_limited': True,
                  'official_runner_completed_schedule': True}
        if not args.base:
            # Move this one disposable PostgreSQL row to a due time without changing machine clocks.
            smoke.run('psql', '-XqAt', env['DATABASE_URL'], '-c',
                      f"UPDATE ci_pipeline_schedules SET next_run_at=now()-interval '1 second' WHERE id={int(schedule['id'])}",
                      env=env)
            items = wait_runs(path, 2)
            assert all(row['source'] == 'schedule' and row['sha'] == sha for row in items)
            time.sleep(3.5)
            assert len(call(path + '/pipelines')) == 2
            next_run = datetime.fromisoformat(call(path)['next_run_at'])
            assert next_run > datetime.now(next_run.tzinfo)
            report['automatic_occurrence_commits_once'] = True
        call(path, 'DELETE', expected=204)
        assert all(row['id'] != schedule['id'] for row in call(schedules))
        path = None
        for kind in ('filtered', 'invalid'):
            branch = f'{label}-{kind}'
            if kind == 'invalid':
                (work / '.gitlab-ci.yml').write_text('bad job:\n  stage: nonexistent\n  script: echo finished\n')
                smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
                smoke.git(env, '-c', 'user.name=Schedule QA', '-c', 'user.email=ci@example.invalid',
                          'commit', '-m', 'Invalid scheduled config [ci skip]', cwd=work)
            smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + branch,
                      credentials=smoke.auth(username, token), cwd=work)
            extra_branches.append(branch)
            wait_branch(branch)
            extra = call(schedules, 'POST', {'description': branch, 'ref': 'refs/heads/' + branch,
                                            'cron': '0 9 * * *', 'cron_timezone': 'Europe/Berlin'}, 201)
            extra_path = schedules + f"/{extra['id']}"
            extra_schedules.append(extra_path)
            call(extra_path + '/play', 'POST', expected=201)
            if kind == 'invalid':
                failed, = wait_runs(extra_path, 1)
                assert failed['source'] == 'schedule' and failed['status'] == 'failed', failed
            else:
                call(extra_path + '/play', 'POST', expected=429)
                time.sleep(4)
                assert call(extra_path + '/pipelines') == []
        report['invalid_config_remains_visible_as_failed'] = True
        report['workflow_filter_prevents_scheduled_pipeline'] = True
        return report
    finally:
        if path:
            api(base, token, path, 'DELETE')
        for extra in extra_schedules:
            api(base, token, extra, 'DELETE')
        for branch in [label, *extra_branches]:
            api(base, token, scope + '/repository/branches/' + quote(branch), 'DELETE')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--project')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.base and not args.project:
        parser.error('provide the path of the disposable private CE project')
    with disposable_server(args.base, prefix='forge-schedules-qa-') as (root, env, base, username, token):
        result = exercise(root, env, base, username, token, args)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
    print('PASS: pipeline schedule, timezone, changes, immediate run and official Runner')
