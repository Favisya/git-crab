"""Verify the original job page on a disposable Forge or pinned GitLab CE."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_conditional_pipeline_browser import PIN, api, ce_browser, run_job, smoke, wait_for


WORKFLOW = {'rules': [{'if': '$CI_PIPELINE_SOURCE == "api"'}]}
TYPED_SCRIPT = 'printf "value=%s\\n" "${{ job.inputs.replicas }}"'
LIVE_SCRIPT = ['echo stock-live-trace-start', 'sleep 85', 'echo stock-live-trace-end']


@contextmanager
def target(root, env, ce_file):
    if ce_file is not None:
        config = json.loads(ce_file.read_text())
        owner, reporter = config['owner'], config['reporter']
        base = owner['base'].rstrip('/')
        location = urlsplit(base)
        assert location.scheme == 'http' and location.hostname == '127.0.0.1'
        status, version = api(base, owner['token'], '/version')
        assert status == 200 and version['version'] == '19.6.2' and PIN.startswith(version['revision'])
        yield base, owner, reporter
        return

    with smoke.cluster(root, env) as database:
        env['DATABASE_URL'] = database
        users = []
        for username in ('owner', 'reporter'):
            token = smoke.run(smoke.BINARY, 'create-user', username, env=env).stdout.decode().strip()
            password = secrets.token_urlsafe(24)
            subprocess.run([smoke.BINARY, 'set-password', username], input=(password + '\n').encode(),
                           env=env, capture_output=True, check=True, timeout=30)
            users.append({'username': username, 'token': token, 'password': password})
        with smoke.application(root, env) as base:
            yield base, *users


def call(base, actor, path, method='GET', payload=None, expected=200):
    status, data = api(base, actor['token'], path, method, payload)
    assert status == expected, (method, path, status, expected)
    return data


def open_job(page, url, title):
    assert page.goto(url, wait_until='domcontentloaded').ok
    expect(page.locator('script[src*="/assets/webpack/pages.projects.jobs.show."]')).to_have_count(1)
    expect(page.get_by_test_id('job-name')).to_contain_text(title, timeout=20000)


def check_trace(root, env, base, owner, project, owner_page, reporter_page, member, runner, job, tag):
    url = f"{base}/{project['path_with_namespace']}/-/jobs/{job['id']}"
    job_path = f"/projects/{project['id']}/jobs/{job['id']}"
    with ThreadPoolExecutor(max_workers=1) as pool:
        running = pool.submit(run_job, root, env, base, owner['token'], project['id'], 'main',
                              tag, runner, {'live'}, b'stock-live-trace-start', 'api',
                              expected_status='canceled', settle_timeout=12)
        open_job(owner_page, url, 'live')
        expect(owner_page.get_by_test_id('job-log-content')).to_contain_text(
            'stock-live-trace-start', timeout=20000)
        open_job(reporter_page, url, 'live')
        expect(reporter_page.get_by_test_id('job-log-content')).to_contain_text('stock-live-trace-start')
        expect(reporter_page.get_by_test_id('cancel-button')).to_have_count(0)
        expect(reporter_page.get_by_test_id('retry-job-link')).to_have_count(0)
        call(base, owner, member, 'DELETE', expected=204)
        for suffix in ('.json', '/trace.json', '/raw'):
            assert reporter_page.request.get(url + suffix, max_redirects=0).status == 404
        with owner_page.expect_response(lambda response: response.request.method == 'POST'
                                        and urlsplit(response.url).path.endswith('/cancel')) as canceled:
            owner_page.get_by_test_id('cancel-button').click()
        assert canceled.value.status == 302
        assert running.result()
    assert call(base, owner, job_path)['status'] == 'canceled'
    raw = owner_page.request.get(url + '/raw').body()
    assert b'stock-live-trace-start' in raw and not any(
        line.strip() == b'stock-live-trace-end' for line in raw.splitlines())
    open_job(owner_page, url, 'live')
    with owner_page.expect_response(lambda response: response.request.method == 'POST'
                                    and urlsplit(response.url).path.endswith('/retry')) as retried:
        owner_page.get_by_test_id('retry-job-link').click()
    assert retried.value.status == 302
    assert urlsplit(retried.value.headers['location']).path != urlsplit(url).path
    assert owner_page.request.get(url + '/raw').body() == raw


def check_inputs(root, env, base, owner, project, page, runner, job, tag):
    path = f"/{project['path_with_namespace']}/-/jobs/"
    url = base + path + str(job['id'])
    job_api = f"/projects/{project['id']}/jobs/{job['id']}"
    wait_for(lambda: call(base, owner, job_api)['status'] == 'manual', 'job did not become manual')
    open_job(page, url, 'verify')
    details = page.request.get(url + '.json').json()
    assert 'cancel_path' not in details
    favicon = page.request.get(base + details['status']['favicon'])
    assert favicon.ok and favicon.headers.get('content-type', '').startswith('image/png')
    numeric = page.get_by_role('spinbutton', name='replicas', exact=True)
    expect(numeric).to_have_value('3', timeout=20000)
    numeric.fill('9')

    def operation(response, name):
        return (urlsplit(response.url).path == '/api/graphql' and
                response.request.post_data and name in response.request.post_data)

    with page.expect_response(lambda response: operation(response, 'jobPlay')) as played:
        page.get_by_test_id('run-manual-job-btn').click()
    assert played.value.status == 200
    assert run_job(root, env, base, owner['token'], project['id'], 'main', tag, runner,
                   {'verify'}, b'value=9', 'api', settle_timeout=12)

    page.set_viewport_size({'width': 390, 'height': 844})
    open_job(page, url, 'verify')
    label = 'Retry job with modified values'
    page.get_by_role('button', name=label, exact=True).click()
    page.get_by_role('list', name=label).get_by_role('button', name=label, exact=True).click()
    expect(numeric).to_have_value('9', timeout=20000)
    numeric.fill('4')
    with page.expect_response(lambda response: operation(response, 'jobRetry')) as retried:
        page.get_by_role('button', name='Run job again', exact=True).click()
    assert retried.value.status == 200
    page.wait_for_url(lambda target: urlsplit(target).path.startswith(path) and target != url)
    new_job = int(urlsplit(page.url).path.rsplit('/', 1)[-1])
    assert run_job(root, env, base, owner['token'], project['id'], 'main', tag, runner,
                   {'verify'}, b'value=4', 'api', settle_timeout=12)
    assert call(base, owner, f"/projects/{project['id']}/jobs/{new_job}")['status'] == 'success'


def exercise(root, env, base, owner, reporter, browser, runner, cases):
    tag = 'stock-job-' + uuid4().hex[:8]
    project = call(base, owner, '/projects', 'POST', {
        'name': tag, 'visibility': 'private', 'default_branch': 'main', 'initialize_with_readme': True,
    }, 201)
    scope = f"/projects/{project['id']}"
    reader = call(base, reporter, '/user')
    member = scope + f"/members/{reader['id']}"
    try:
        call(base, owner, scope + '/members', 'POST', {'user_id': reader['id'], 'access_level': 20}, 201)
        config = {'workflow': WORKFLOW}
        if 'trace' in cases:
            config['live'] = {'tags': [tag + '-live'], 'script': LIVE_SCRIPT}
        if 'inputs' in cases:
            config['verify'] = {'tags': [tag], 'when': 'manual', 'allow_failure': True,
                                'inputs': {'replicas': {'type': 'number', 'default': 3}},
                                'script': [TYPED_SCRIPT]}
        call(base, owner, scope + '/repository/commits', 'POST', {
            'branch': 'main', 'commit_message': 'Original job page fixture',
            'actions': [{'action': 'create', 'file_path': '.gitlab-ci.yml', 'content': json.dumps(config)}],
        }, 201)
        pipeline = call(base, owner, scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
        jobs = {job['name']: job for job in wait_for(
            lambda: call(base, owner, scope + f"/pipelines/{pipeline['id']}/jobs"), 'jobs did not appear')}
        with ce_browser.browser_context(browser, base, 'desktop') as owning, \
             ce_browser.browser_context(browser, base, 'desktop') as reporting:
            owner_page, reporter_page = owning.new_page(), reporting.new_page()
            ce_browser.sign_in(owner_page, owner, base, proxied=False)
            if 'trace' in cases:
                ce_browser.sign_in(reporter_page, reporter, base, proxied=False)
                check_trace(root, env, base, owner, project, owner_page, reporter_page, member,
                            runner, jobs['live'], tag + '-live')
            if 'inputs' in cases:
                check_inputs(root, env, base, owner, project, owner_page, runner, jobs['verify'], tag)
    finally:
        call(base, owner, scope, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ce', type=Path, help='Private JSON with owner and reporter credentials for pinned CE')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--case', choices=['trace', 'inputs'], action='append')
    arguments = parser.parse_args()
    if not arguments.ce and not os.getenv('FORGE_STOCK_ASSETS_DIR'):
        parser.error('set FORGE_STOCK_ASSETS_DIR to the verified original job page asset package')
    cases = arguments.case or ['trace', 'inputs']
    with tempfile.TemporaryDirectory(prefix='stock-job-browser-') as tmp, sync_playwright() as driver:
        root, env = Path(tmp), dict(os.environ)
        with target(root, env, arguments.ce) as (base, owner, reporter), \
             driver.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
            exercise(root, env, base, owner, reporter, browser, arguments.runner, cases)
    print(json.dumps({'stock_job_browser': 'passed', 'cases': sorted(cases)}))
