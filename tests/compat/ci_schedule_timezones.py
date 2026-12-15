"""Compare pipeline schedules using Rails timezone names and IANA identifiers."""

import argparse
from datetime import datetime, timezone
import json
from pathlib import Path
from uuid import uuid4
from zoneinfo import ZoneInfo

from run import PIN, api, git, disposable_server


def spring_gap():
    eastern = ZoneInfo('America/New_York')
    now = datetime.now(timezone.utc)
    for target_year in (now.year, now.year + 1):
        day = next(day for day in range(8, 15) if datetime(target_year, 3, day).weekday() == 6)
        after_gap = datetime(target_year, 3, day, 3, tzinfo=eastern)
        if after_gap.astimezone(timezone.utc) > now:
            break
    missing = datetime(target_year, 3, day, 2, 15)
    for year in range(now.year, target_year + 2):
        wall_time = missing.replace(year=year)
        utc = wall_time.replace(tzinfo=eastern).astimezone(timezone.utc)
        if utc > now and utc.astimezone(eastern).replace(tzinfo=None) == wall_time:
            # The pinned deployment's worker picks up a minute-15 occurrence at minute 23.
            return f'15 2 {day} 3 *', utc.replace(minute=23)
    raise AssertionError('missing next valid spring occurrence')


def exercise(base, token):
    def call(path, method='GET', body=None, expected=200):
        status, response = api(base, token, path, method, body)
        assert status == expected, (path, method, status, expected)
        return response

    project = call('/projects', 'POST', {
        'name': 'schedule-timezones-' + uuid4().hex[:8], 'visibility': 'private',
        'initialize_with_readme': True, 'default_branch': 'main',
    }, 201)
    scope = f"/projects/{project['id']}"
    schedules = scope + '/pipeline_schedules'
    winter = '0 9 15 1 *'
    summer = '0 9 15 7 *'

    def create(timezone, cron=winter, expected=201):
        return call(schedules, 'POST', {
            'description': timezone, 'ref': 'refs/heads/main', 'cron': cron,
            'cron_timezone': timezone, 'active': False,
        }, expected)

    def utc_time(schedule):
        return datetime.fromisoformat(schedule['next_run_at']).strftime('%H:%M')

    try:
        aligned = create('America/Los_Angeles', '3 9 15 1 *')
        assert utc_time(aligned) == '17:13', aligned

        pairs = [
            ('Pacific Time (US & Canada)', 'America/Los_Angeles', winter, '17:03'),
            ('Pacific Time (US & Canada)', 'America/Los_Angeles', summer, '16:03'),
            ('Eastern Time (US & Canada)', 'America/New_York', winter, '14:03'),
            ('Kathmandu', 'Asia/Kathmandu', winter, '03:23'),
        ]
        observed = []
        for label, identifier, cron, expected in pairs:
            explicit = create(identifier, cron)
            alias = create(label, cron)
            assert explicit['cron_timezone'] == identifier
            assert alias['cron_timezone'] == label
            assert alias['next_run_at'] == explicit['next_run_at'], (alias, explicit)
            assert utc_time(alias) == expected, (alias, expected)
            observed.append([label, identifier, cron, expected])

        path = schedules + f"/{alias['id']}"
        edited = call(path, 'PUT', {'cron_timezone': 'Pacific Time (US & Canada)'})
        assert edited['cron_timezone'] == 'Pacific Time (US & Canada)'
        assert utc_time(edited) == '17:03', edited
        assert call(path)['next_run_at'] == edited['next_run_at']

        skipped_cron, expected = spring_gap()
        skipped = create('Eastern Time (US & Canada)', skipped_cron)
        actual = datetime.fromisoformat(skipped['next_run_at'])
        assert actual == expected, (skipped_cron, str(actual), str(expected))

        create('Mars/Olympus_Mons', expected=400)
        assert len(call(schedules)) == len(pairs) * 2 + 2
        return {'matching_utc_occurrences': observed,
                'default_worker_alignment_utc': utc_time(aligned),
                'update_retains_rails_name_and_recalculates_next_run': True,
                'spring_cron_next_valid_utc_occurrence': [skipped_cron, expected.isoformat()],
                'invalid_timezone_does_not_create_schedule': True}
    finally:
        call(scope, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='forge-schedule-timezones-') as (root, env, base, _, token):
        result = exercise(base, token)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
