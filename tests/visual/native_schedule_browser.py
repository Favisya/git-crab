"""Exercise the original schedule screens directly on stock CE or Rust."""

import argparse
from contextlib import contextmanager
from datetime import UTC, datetime
import json
import os
from pathlib import Path
import re
import sys
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4
from zoneinfo import ZoneInfo

from playwright.sync_api import expect, sync_playwright

from ce_schedule_browser import INACTIVE, operation, project, smoke, wait_for
from ce_native_branch import ce_browser

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import work_item_session

TITLE = 'DST and ownership check'
PROTECTED = 'Protected ref check'
BRANCH = 'deploy/stable'
TIMEZONE = 'America/New_York'
CRON = '3 9 1 6 *'


@contextmanager
def forge_backend(root, env):
    with smoke.cluster(root, env) as database:
        env['DATABASE_URL'] = database
        users = []
        for name in ('schedule-owner', 'schedule-peer'):
            token = smoke.run(smoke.BINARY, 'create-user', name, env=env).stdout.decode().strip()
            users.append({'username': name, 'token': token,
                          'password': work_item_session.password(env, name)})
        with smoke.application(root, env) as base:
            yield base, users


def signed_in(browser, base, user, device, stock, requests):
    context = ce_browser.browser_context(browser, base, device)
    context.on('request', lambda request: requests.add(urlsplit(request.url).netloc)
               if urlsplit(request.url).scheme in {'http', 'https'} else None)
    page = context.new_page()
    if stock:
        page.goto(base + '/users/sign_in')
        page.get_by_test_id('username-field').fill(user['username'])
        page.get_by_test_id('password-field').fill(user['password'])
        page.get_by_test_id('sign-in-button').click()
        page.wait_for_url(lambda url: urlsplit(url).path != '/users/sign_in')
    else:
        work_item_session.sign_in(page, base, user['username'], user['password'])
    return context, page


def schedule_row(page, description):
    panel = page.locator('[role="tabpanel"]:visible')
    return panel.get_by_test_id('pipeline-schedule-table-row').filter(
        has=page.get_by_test_id('pipeline-schedule-description').get_by_text(description, exact=True),
    )


def mutate(page, name, action):
    with page.expect_response(lambda response: operation(response.request) == name) as pending:
        action()
    response = pending.value
    assert response.status == 200, (name, response.status)
    return response


def screenshot(page, output, name):
    if output:
        output.mkdir(parents=True, exist_ok=True)
        page.evaluate('document.fonts.ready')
        page.screenshot(path=output / f'{name}.png')


def exercise(browser, stock, root, env, base, owner, peer, label, output):
    requests = set()
    with project(root, env, base, owner, peer, 'schedule-native-' + uuid4().hex[:8]) as fixture:
        call = fixture['call']
        scope = fixture['scope']
        schedules = fixture['schedules']
        url = base + '/' + fixture['path'] + '/-/pipeline_schedules'
        peer_id = call('/user', credential=peer['token'])['id']
        member = scope + f'/members/{peer_id}'
        call(scope + '/repository/branches', 'POST', {'branch': BRANCH, 'ref': 'main'}, 201)
        call(scope + '/protected_branches', 'POST', {
            'name': BRANCH, 'merge_access_level': 40, 'push_access_level': 40,
        }, 201)
        call(schedules, 'POST', {'description': PROTECTED, 'ref': 'refs/heads/' + BRANCH,
                                 'cron': CRON, 'cron_timezone': TIMEZONE}, 201)

        owner_context, page = signed_in(browser, base, owner, 'desktop', stock, requests)
        with owner_context:
            assert page.goto(url).ok
            expect(schedule_row(page, INACTIVE)).to_be_visible()
            expect(page.locator('[role="tabpanel"]:visible thead')).to_be_visible()
            expect(page.locator('.gl-tabs')).to_have_css('display', 'block')
            screenshot(page, output, f'{label}-schedules-desktop')
            page.get_by_test_id('pipeline-schedules-inactive-tab').press('Enter')
            expect(schedule_row(page, PROTECTED)).to_have_count(0)
            page.get_by_test_id('new-schedule-button').press('Enter')
            page.wait_for_url(url + '/new')
            expect(page.locator('main form')).to_have_css('display', 'block')
            page.get_by_test_id('schedule-description').fill(TITLE)
            page.locator('#schedule-timezone').get_by_role('button').click()
            page.get_by_role('option', name=re.compile(r'\] Eastern Time \(US & Canada\)$')).click()
            expect(page.locator('#user_timezone')).to_have_value(TIMEZONE)
            page.locator('#schedule_cron').fill(CRON)
            screenshot(page, output, f'{label}-schedule-new-desktop')
            mutate(page, 'createPipelineSchedule', page.get_by_test_id('schedule-submit-button').click)
            page.wait_for_url(url)
            expect(schedule_row(page, TITLE)).to_be_visible()
            record, = (item for item in call(schedules) if item['description'] == TITLE)
            route = schedules + f"/{record['id']}"
            next_run = datetime.fromisoformat(record['next_run_at'])
            local = next_run.astimezone(ZoneInfo(TIMEZONE))
            assert record['ref'] == 'refs/heads/main' and record['cron_timezone'] == TIMEZONE
            assert (local.month, local.day, local.hour) == (6, 1, 9), local.isoformat()
            utc_run = next_run.astimezone(UTC)
            assert utc_run.hour == 13, utc_run.isoformat()

            schedule_row(page, TITLE).get_by_test_id('edit-pipeline-schedule-btn').click()
            page.wait_for_url(url + f"/{record['id']}/edit")
            expect(page.get_by_test_id('schedule-description')).to_have_value(TITLE)
            expect(page.locator('#user_timezone')).to_have_value(TIMEZONE)
            page.get_by_role('checkbox', name='Activated').press('Space')
            mutate(page, 'updatePipelineSchedule', page.get_by_test_id('schedule-submit-button').click)
            page.wait_for_url(url)
            assert not call(route)['active']
            page.get_by_test_id('pipeline-schedules-inactive-tab').click()
            expect(schedule_row(page, TITLE)).to_be_visible()

        peer_context, page = signed_in(browser, base, peer, 'mobile', stock, requests)
        with peer_context:
            assert page.goto(url).ok
            reporter = schedule_row(page, TITLE)
            expect(reporter).to_be_visible()
            expect(page.locator('[role="tabpanel"]:visible thead')).to_be_hidden()
            screenshot(page, output, f'{label}-schedules-mobile')
            for action in ('play', 'edit', 'delete', 'take-ownership'):
                expect(reporter.get_by_test_id(f'{action}-pipeline-schedule-btn')).to_have_count(0)
            assert page.goto(url + '/new').status in (403, 404)
            assert page.goto(url + f"/{record['id']}/edit").status in (403, 404)

            call(member, 'PUT', {'access_level': 30})
            assert page.goto(url).ok
            protected = schedule_row(page, PROTECTED)
            expect(protected).to_be_visible()
            expect(protected.get_by_test_id('play-pipeline-schedule-btn')).to_have_count(0)
            expect(protected.get_by_test_id('edit-pipeline-schedule-btn')).to_have_count(0)

            call(member, 'PUT', {'access_level': 40})
            assert page.reload().ok
            schedule_row(page, TITLE).get_by_test_id('take-ownership-pipeline-schedule-btn').click()
            button = page.get_by_role('dialog').get_by_role('button', name='Take ownership')
            take = mutate(page, 'takeOwnership', button.click)
            assert not take.json().get('errors')
            wait_for(lambda: call(route)['owner']['username'] == peer['username'], 'ownership did not persist')
            schedule_row(page, TITLE).get_by_test_id('edit-pipeline-schedule-btn').click()
            page.wait_for_url(url + f"/{record['id']}/edit")
            expect(page.get_by_test_id('schedule-description')).to_have_value(TITLE)
            page.get_by_role('checkbox', name='Activated').press('Space')
            mutate(page, 'updatePipelineSchedule', page.get_by_test_id('schedule-submit-button').click)
            page.wait_for_url(url)
            assert call(route)['active']
            page.get_by_test_id('pipeline-schedules-active-tab').click()
            play = schedule_row(page, TITLE).get_by_test_id('play-pipeline-schedule-btn')
            mutate(page, 'playPipelineSchedule', play.click)
            wait_for(lambda: bool(call(route + '/pipelines')), 'manual play did not create a pipeline')
            pipeline, = call(route + '/pipelines')
            assert pipeline['sha'] == fixture['sha'] and pipeline['ref'] == 'main'
            # Exercise the same CE reload after the asynchronous play on both servers.
            assert page.reload().ok
            last_pipeline = schedule_row(page, TITLE).get_by_test_id('last-pipeline-status')
            expect(last_pipeline.get_by_test_id('pipeline-schedule-status-text')).to_have_count(0)
            expect(last_pipeline).to_have_text(re.compile(r'\w+'))
            schedule_row(page, TITLE).get_by_test_id('delete-pipeline-schedule-btn').click()
            delete = page.get_by_role('dialog').get_by_role('button', name='Delete scheduled pipeline')
            mutate(page, 'deletePipelineSchedule', delete.click)
            expect(schedule_row(page, TITLE)).to_have_count(0)
            call(route, status=404)
            assert call(scope + f"/pipelines/{pipeline['id']}")['sha'] == fixture['sha']

        if not stock:
            assert requests == {urlsplit(base).netloc}, requests
    return {'read': True, 'create': True, 'next_run_utc': utc_run.isoformat(), 'disable': True, 'enable': True,
            'reporter_read_only': True, 'developer_protected': True, 'take_ownership': True, 'play': True,
            'delete_retains_pipeline': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ce', type=Path)
    parser.add_argument('--peer-ce', type=Path)
    parser.add_argument('--base', default='http://127.0.0.1:29841')
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    assert bool(args.ce) == bool(args.peer_ce)
    env = os.environ.copy()
    with tempfile.TemporaryDirectory(prefix='native-schedules-') as temp:
        root = Path(temp)
        with sync_playwright() as driver, driver.chromium.launch(executable_path=env.get('CHROMIUM')) as browser:
            if args.ce:
                label = 'ce'
                users = [json.loads(path.read_text()) for path in (args.ce, args.peer_ce)]
                result = exercise(browser, True, root, env, args.base.rstrip('/'), *users, label, args.output)
            else:
                label = 'forge'
                with forge_backend(root, env) as (base, users):
                    result = exercise(browser, False, root, env, base, *users, label, args.output)
    if args.output:
        (args.output / f'{label}-native-schedules.json').write_text(json.dumps(result, indent=2) + '\n')
        reference = args.output / 'ce-native-schedules.json'
        if label == 'forge' and reference.exists():
            assert result == json.loads(reference.read_text())
    print(f'PASS {label}: native Chromium schedule CRUD, roles, protected ref, DST, manual play')
