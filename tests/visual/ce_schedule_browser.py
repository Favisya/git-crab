"""Run the original CE schedule UI against CE and a disposable Rust backend."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import sys
import tempfile
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen
from uuid import uuid4

from playwright.sync_api import TimeoutError as BrowserTimeout
from playwright.sync_api import expect, sync_playwright

from ce_native_branch import ce_browser

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'compat'))
from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, smoke

OPERATIONS = {
    'getPipelineSchedulesQuery', 'createPipelineSchedule', 'updatePipelineSchedule',
    'playPipelineSchedule', 'deletePipelineSchedule',
}
MUTATIONS = {
    'createPipelineSchedule': 'pipelineScheduleCreate',
    'updatePipelineSchedule': 'pipelineScheduleUpdate',
    'playPipelineSchedule': 'pipelineSchedulePlay',
    'deletePipelineSchedule': 'pipelineScheduleDelete',
}
TITLE = 'Browser schedule'
INACTIVE = 'Browser inactive schedule'
EDITED = 'Browser inactive schedule edited'
CRON = '0 9 1 1 *'
EDITED_CRON = '0 10 1 1 *'


@contextmanager
def forge_backend(root, env, owner, peer, first_schedule_id):
    with smoke.cluster(root, env) as database:
        env['DATABASE_URL'] = database
        users = {}
        for user in (owner, peer):
            name = user['username']
            token = smoke.run(smoke.BINARY, 'create-user', name, env=env).stdout.decode().strip()
            users[name] = {'username': name, 'token': token}
        # Give the seeded schedule the same ID as its CE counterpart so the
        # original Rails edit page and GraphQL use the same fixture URL.
        assert isinstance(first_schedule_id, int) and first_schedule_id > 0
        smoke.run('psql', database, '-v', 'ON_ERROR_STOP=1', '-c',
                  "SELECT setval(pg_get_serial_sequence('ci_pipeline_schedules','id'), "
                  f"{first_schedule_id}, false)", env=env)
        with smoke.application(root, env) as base:
            yield base, users[owner['username']], users[peer['username']]


@contextmanager
def project(root, env, base, owner, peer, label):
    def call(path, method='GET', data=None, status=200, credential=owner['token']):
        observed, result = api(base, credential, path, method, data)
        assert observed == status, (method, path, observed, status)
        return result

    row = call('/projects', 'POST', {'name': label, 'visibility': 'private', 'auto_devops_enabled': False}, 201)
    scope = f"/projects/{row['id']}"
    path = row['path_with_namespace']
    try:
        peer_id = call('/user', credential=peer['token'])['id']
        call(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 20}, 201)
        work = root / 'client'
        smoke.git(env, 'init', '-b', 'main', work)
        marker = b'ce-original-schedule-browser'
        (work / '.gitlab-ci.yml').write_text(f"""workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "schedule"'
scheduled:
  tags: ['{label}']
  script: ['echo {marker.decode()}']
""")
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Schedule Browser QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Add scheduled test job', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + path + '.git', 'HEAD:refs/heads/main', cwd=work,
                  credentials=smoke.auth(owner['username'], owner['token']))
        wait_for(lambda: api(base, owner['token'], scope + '/repository/branches/main')[0] == 200,
                 'test branch was not visible')
        schedules = scope + '/pipeline_schedules'
        standby = call(schedules, 'POST', {
            'description': INACTIVE, 'ref': 'refs/heads/main', 'cron': CRON, 'active': False,
        }, 201)
        yield {'base': base, 'path': path, 'scope': scope, 'call': call, 'owner': owner, 'peer': peer,
               'id': row['id'], 'schedules': schedules, 'standby': standby['id'], 'marker': marker, 'sha': sha}
    finally:
        call(scope, 'DELETE', status=202)


def operation(request):
    if request.method != 'POST' or urlsplit(request.url).path != '/api/graphql':
        return None
    body = request.post_data_json
    return body.get('operationName') if isinstance(body, dict) else None


def mount_rust_graphql(context, ce_base, fixture, actor, forwarded):
    # The original app and session come from CE. Only the fixture's unchanged
    # GraphQL requests go to the second backend with an equivalent test user.
    def dispatch(route):
        name = operation(route.request)
        if name not in OPERATIONS:
            route.fallback()
            return
        payload = route.request.post_data_json
        scope = payload.get('variables', {}).get('input', payload.get('variables', {}))
        assert scope.get('projectPath', fixture['path']) == fixture['path']
        body = route.request.post_data_buffer
        request = Request(fixture['base'] + '/api/graphql', method='POST', data=body,
                          headers={'PRIVATE-TOKEN': actor['token'], 'Content-Type': 'application/json'})
        try:
            with urlopen(request, timeout=30) as result:
                assert result.headers.get('Cache-Control') == 'no-store'
                status, body = result.status, result.read()
        except HTTPError as error:
            status, body = error.code, error.read()
        forwarded.append(name)
        route.fulfill(status=status, body=body, content_type='application/json',
                      headers={'Cache-Control': 'no-store'})

    context.route(ce_base + '/api/graphql', dispatch)


def browser_flow(args, browser, root, env, ce_base, ce_users, fixture, port, rust):
    forwarded = []
    url = ce_base + '/' + fixture['path'] + '/-/pipeline_schedules'
    owner, peer = ce_users
    call = fixture['call']

    def new_context(user, selected):
        context = ce_browser.browser_context(browser, ce_base, 'desktop', port)
        if rust:
            mount_rust_graphql(context, ce_base, fixture, selected, forwarded)
        page = context.new_page()
        ce_browser.sign_in(page, user, ce_base, True)
        return context, page

    def row(page, description):
        panel = page.locator('[role="tabpanel"]:visible')
        return panel.get_by_test_id('pipeline-schedule-table-row').filter(
            has=page.get_by_test_id('pipeline-schedule-description').get_by_text(description, exact=True))

    def assert_mutation(response, operation_name):
        assert response.status == 200, response.status
        payload = response.json()
        assert set(payload) == {'data'}, payload
        assert payload['data'][MUTATIONS[operation_name]]['errors'] == [], payload

    owner_context, page = new_context(owner, fixture['owner'])
    try:
        with page.expect_response(lambda response: operation(response.request) == 'getPipelineSchedulesQuery'):
            assert page.goto(url, wait_until='domcontentloaded').ok
        expect(row(page, INACTIVE)).to_be_visible(timeout=30000)
        page.get_by_test_id('pipeline-schedules-inactive-tab').click()
        expect(row(page, INACTIVE)).to_be_visible()
        row(page, INACTIVE).get_by_test_id('edit-pipeline-schedule-btn').click()
        page.wait_for_url(url + f"/{fixture['standby']}/edit", timeout=30000)
        description = page.get_by_test_id('schedule-description')
        expect(description).to_have_value(INACTIVE, timeout=30000)
        description.fill(EDITED)
        page.locator('#schedule_cron').fill(EDITED_CRON)
        with page.expect_response(lambda response: operation(response.request) == 'updatePipelineSchedule',
                                  timeout=30000) as edited:
            page.get_by_test_id('schedule-submit-button').click()
        changes = edited.value.request.post_data_json['variables']['input']
        assert changes['description'] == EDITED and changes['cron'] == EDITED_CRON
        assert changes['active'] is False
        assert edited.value.status == 200
        page.wait_for_url(url, timeout=30000)
        expect(row(page, EDITED)).to_be_visible(timeout=30000)
        standby_path = fixture['schedules'] + f"/{fixture['standby']}"
        assert call(standby_path)['cron'] == EDITED_CRON

        page.get_by_test_id('new-schedule-button').click()
        page.wait_for_url(url + '/new', timeout=30000)
        page.get_by_test_id('schedule-description').fill(TITLE)
        timezone = page.locator('#user_timezone')
        if not timezone.input_value():
            page.locator('#schedule-timezone').get_by_role('button').click()
            page.get_by_role('option', name=re.compile(r'\] UTC$')).click()
        expect(timezone).not_to_have_value('')
        page.locator('#schedule_cron').fill(CRON)
        submit = page.get_by_test_id('schedule-submit-button')
        expect(submit).to_be_enabled(timeout=30000)
        invalid = page.locator('main form :invalid').evaluate_all(
            '(inputs) => inputs.map((input) => [input.name, input.validationMessage])')
        assert not invalid, invalid
        submitted_operations = []
        page.on('request', lambda request: submitted_operations.append(name) if (name := operation(request)) else None)
        try:
            with page.expect_response(lambda response: operation(response.request) == 'createPipelineSchedule',
                                      timeout=30000) as created:
                submit.click()
        except BrowserTimeout as error:
            raise AssertionError(('form did not submit expected operation', submitted_operations)) from error
        request = created.value.request.post_data_json['variables']['input']
        assert request['description'] == TITLE and request['cron'] == CRON and request['active'] is True
        assert request['cronTimezone']
        page.wait_for_url(url, timeout=30000)
        # The original create form visits the list immediately, so inspect the
        # persisted result rather than a discarded browser response buffer.
        assert created.value.status == 200
        visible = [item for item in call(fixture['schedules']) if item['description'] == TITLE]
        assert len(visible) == 1 and visible[0]['active']
        item, = visible
        api_schedule = fixture['schedules'] + f"/{item['id']}"
        assert item['cron'] == CRON and item['ref'] == 'refs/heads/main'
        page.get_by_test_id('pipeline-schedules-active-tab').click()
        expect(row(page, TITLE)).to_be_visible()
        expect(row(page, EDITED)).to_have_count(0)

        peer_context, peer_page = new_context(peer, fixture['peer'])
        try:
            assert peer_page.goto(url, wait_until='domcontentloaded').ok
            reporter_row = row(peer_page, TITLE)
            expect(reporter_row).to_be_visible(timeout=30000)
            for action in ('play', 'edit', 'delete'):
                expect(reporter_row.get_by_test_id(f'{action}-pipeline-schedule-btn')).to_have_count(0)
        finally:
            peer_context.close()

        with page.expect_response(lambda response: operation(response.request) == 'playPipelineSchedule',
                                  timeout=30000) as played:
            row(page, TITLE).get_by_test_id('play-pipeline-schedule-btn').click()
        assert_mutation(played.value, 'playPipelineSchedule')
        wait_for(lambda: bool(call(api_schedule + '/pipelines')), 'browser play did not create a pipeline')
        run_job(root, env, fixture['base'], fixture['owner']['token'], fixture['id'], 'main',
                fixture['path'].rsplit('/', 1)[-1], args.runner, {'scheduled'},
                trace_marker=fixture['marker'], pipeline_source='schedule')
        pipeline, = call(api_schedule + '/pipelines')
        assert pipeline['sha'] == fixture['sha'] and pipeline['status'] == 'success'
        assert page.reload(wait_until='domcontentloaded').ok
        status = row(page, TITLE).get_by_test_id('last-pipeline-status')
        expect(status).to_contain_text('passed', ignore_case=True, timeout=30000)

        row(page, TITLE).get_by_test_id('delete-pipeline-schedule-btn').click()
        delete = page.get_by_role('dialog').get_by_role('button', name='Delete scheduled pipeline')
        with page.expect_response(lambda response: operation(response.request) == 'deletePipelineSchedule',
                                  timeout=30000) as deleted:
            delete.click()
        assert_mutation(deleted.value, 'deletePipelineSchedule')
        expect(row(page, TITLE)).to_have_count(0, timeout=30000)
        call(api_schedule, status=404)
        retained = call(fixture['scope'] + f"/pipelines/{pipeline['id']}")
        assert retained['status'] == 'success' and retained['sha'] == fixture['sha']
        assert call(standby_path)['description'] == EDITED
    finally:
        owner_context.close()

    if rust:
        assert set(forwarded) == OPERATIONS, forwarded
    return {'original_ce_schedule_form_creates_selected_cron_and_branch': True,
            'original_ce_schedule_edit_form_loads_and_persists_changes': True,
            'original_active_and_inactive_tabs_filter_rows': True,
            'reporter_sees_schedule_without_mutation_actions': True,
            'original_play_button_starts_a_real_runner_job': True,
            'original_table_renders_completed_runner_status': True,
            'original_delete_dialog_preserves_the_completed_pipeline': True}


def exercise(args, owner, peer):
    ce_base = owner['base'].rstrip('/')
    assert peer['base'].rstrip('/') == ce_base and urlsplit(ce_base).hostname == '127.0.0.1'
    label = 'schedule-browser-' + uuid4().hex[:8]
    with tempfile.TemporaryDirectory(prefix='ce-schedule-browser-') as temporary:
        root = Path(temporary)
        ce_root, forge_root = (root / name for name in ('ce', 'forge'))
        for case in (ce_root, forge_root):
            case.mkdir()
        ce_env, forge_env = os.environ.copy(), os.environ.copy()
        with project(ce_root, ce_env, ce_base, owner, peer, label) as stock:
            with forge_backend(forge_root, forge_env, owner, peer, stock['standby']) as (base, forge_owner, forge_peer):
                with project(forge_root, forge_env, base, forge_owner, forge_peer, label) as rust:
                    assert stock['path'] == rust['path'] and stock['standby'] == rust['standby']
                    with ce_browser.gateway(args.gateway, ce_base, ce_base) as (port, _):
                        with sync_playwright() as p, p.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                            ce_checks = browser_flow(args, browser, ce_root, ce_env, ce_base, (owner, peer),
                                                     stock, port, False)
                            forge_checks = browser_flow(args, browser, forge_root, forge_env, ce_base, (owner, peer),
                                                        rust, port, True)
                            assert ce_checks == forge_checks
    return ce_checks | {'rust_browser_graphql_requests_unmodified': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'ce', 'peer-ce', 'runner', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    options = parser.parse_args()
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    print(json.dumps(exercise(options, json.loads(options.ce.read_text()),
                              json.loads(options.peer_ce.read_text())), indent=2))
