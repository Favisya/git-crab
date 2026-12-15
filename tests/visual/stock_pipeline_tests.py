"""Verify native GitLab pipeline Tests with an official Runner's JUnit report."""

import argparse
import json
import os
from pathlib import Path
from shlex import quote
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from stock_job import call, ce_browser, run_job, target


JUNIT = '''<testsuite name="native-tests" time="1.25" tests="2" failures="1">
<testcase classname="report.fixture" name="native-pass" time="0.25" file="spec/sample_spec.rb" />
<testcase classname="report.fixture" name="native-failure" time="1" file="spec/sample_spec.rb"><failure>Native failure message</failure><system-out>[[ATTACHMENT|failure.png]]</system-out></testcase>
</testsuite>'''
PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRuoAAAAASUVORK5CYII='


def exercise(root, env, base, owner, browser, args):
    tag = 'stock-test-report-' + uuid4().hex[:8]
    options = {'name': tag, 'default_branch': 'main', 'visibility': 'private',
               'initialize_with_readme': True, 'auto_devops_enabled': False}
    if args.ce:
        options['shared_runners_enabled'] = False
    project = call(base, owner, '/projects', 'POST', options, 201)
    project_api = f"/projects/{project['id']}"
    try:
        config = {'workflow': {'rules': [{'if': '$CI_PIPELINE_SOURCE == "api"'}]}, 'tests': {
            'tags': [tag], 'script': ['printf %s ' + quote(JUNIT) + ' > report.xml',
                                     'printf %s ' + quote(PNG) + ' | base64 -d > failure.png'],
            'artifacts': {'paths': ['failure.png'], 'reports': {'junit': 'report.xml'}},
        }}
        call(base, owner, project_api + '/repository/commits', 'POST', {
            'branch': 'main', 'commit_message': 'Native test report',
            'actions': [{'action': 'create', 'file_path': '.gitlab-ci.yml', 'content': json.dumps(config)}],
        }, 201)
        pipeline = call(base, owner, project_api + '/pipeline', 'POST', {'ref': 'main'}, 201)
        assert run_job(root, env, base, owner['token'], project['id'], 'main', tag,
                       args.runner, {'tests'}, None, 'api', settle_timeout=25)
        job, = call(base, owner, project_api + f"/pipelines/{pipeline['id']}/jobs")
        assert job['status'] == 'success'
        project_path = '/' + project['path_with_namespace']
        pipeline_url = f"{base}{project_path}/-/pipelines/{pipeline['id']}"
        with ce_browser.browser_context(browser, base, 'desktop') as context:
            page = context.new_page()
            ce_browser.sign_in(page, owner, base, proxied=False)
            assert page.goto(pipeline_url, wait_until='domcontentloaded').ok
            expect(page.locator('script[src*="/assets/webpack/pages.projects.pipelines.show."]')).to_have_count(1)
            summary = page.request.get(pipeline_url + '/tests/summary.json')
            assert summary.ok
            total = summary.json()['total']
            assert (total['count'], total['success'], total['failed'], total['time']) == (2, 1, 1, 1.25)
            assert summary.json()['test_suites'][0]['build_ids'] == [job['id']]

            suite_url = pipeline_url + '/tests/suite.json'
            suite = page.request.get(suite_url, params={'build_ids[]': str(job['id'])})
            assert suite.ok and suite.json()['name'] == 'tests'
            failure, passed = suite.json()['test_cases']
            assert (failure['name'], failure['status'], passed['name'], passed['status']) == (
                'native-failure', 'failed', 'native-pass', 'success')
            attachment = urlsplit(failure['attachment_url'])
            assert attachment.netloc == urlsplit(base).netloc
            assert attachment.path == f"{project_path}/-/jobs/{job['id']}/artifacts/file/failure.png"
            assert page.request.get(suite_url, params={'build_ids[]': '9223372036854775807'}).status == 404
            assert page.request.get(suite_url).status == 404

            page.get_by_role('tab', name='Tests').click()
            expect(page.get_by_text('tests', exact=True).first).to_be_visible(timeout=25000)
            page.get_by_text('tests', exact=True).first.click()
            expect(page.get_by_text('native-failure', exact=True)).to_be_visible(timeout=25000)
            assert urlsplit(page.url).path == urlsplit(pipeline_url + '/test_report').path
            assert page.reload(wait_until='domcontentloaded').ok
            expect(page.get_by_role('tab', name='Tests')).to_have_attribute('aria-selected', 'true')
    finally:
        call(base, owner, project_api, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ce', type=Path, help='Private JSON with fixture owner and reporter credentials for pinned CE')
    parser.add_argument('--runner', type=Path, required=True)
    args = parser.parse_args()
    if not args.ce and not os.getenv('FORGE_STOCK_ASSETS_DIR'):
        parser.error('set FORGE_STOCK_ASSETS_DIR to the verified original pipeline page asset package')
    with tempfile.TemporaryDirectory(prefix='stock-pipeline-tests-') as name, sync_playwright() as driver:
        root, env = Path(name), dict(os.environ)
        with target(root, env, args.ce) as (base, owner, _), \
             driver.chromium.launch(executable_path=env.get('CHROMIUM')) as browser:
            exercise(root, env, base, owner, browser, args)
    print('PASS: native Tests tab, real JUnit suite, attachment link and deep reload')
