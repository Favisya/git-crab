"""Verify native JUnit failure history from real default- and feature-branch Runner jobs."""

import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
from shlex import quote
import tempfile
from uuid import uuid4

from playwright.sync_api import sync_playwright

from stock_job import call, ce_browser, run_job, target, wait_for


REPORT = ('<testsuite name="history" tests="1" failures="1">'
          '<testcase classname="sample" name="fails persistently"><failure>always fails</failure>'
          '</testcase></testsuite>')


def exercise(root, env, base, owner, outsider, browser, args):
    with ExitStack() as cleanup:
        def fixture(exit_code):
            tag = 'stock-test-history-' + uuid4().hex[:8]
            options = {'name': tag, 'default_branch': 'main', 'visibility': 'private',
                       'initialize_with_readme': True, 'auto_devops_enabled': False}
            if args.ce:
                options['shared_runners_enabled'] = False
            project = call(base, owner, '/projects', 'POST', options, 201)
            scope = '/projects/' + str(project['id'])
            cleanup.callback(call, base, owner, scope, 'DELETE', expected=202)
            config = {'workflow': {'rules': [{'if': '$CI_PIPELINE_SOURCE == "api"'}]}, 'test': {
                'tags': [tag], 'script': ['printf %s ' + quote(REPORT) + ' > report.xml',
                                         'echo history-fixture-start', f'exit {exit_code}'],
                'artifacts': {'reports': {'junit': 'report.xml'}},
            }}
            call(base, owner, scope + '/repository/commits', 'POST', {
                'branch': 'main', 'commit_message': 'Recent JUnit failures fixture',
                'actions': [{'action': 'create', 'file_path': '.gitlab-ci.yml', 'content': json.dumps(config)}],
            }, 201)
            return project, scope, tag

        def run(fixture_data, ref, status='failed'):
            project, scope, tag = fixture_data
            pipeline = call(base, owner, scope + '/pipeline', 'POST', {'ref': ref}, 201)
            assert run_job(root, env, base, owner['token'], project['id'], ref, tag, args.runner, {'test'},
                           b'history-fixture-start', 'api', expected_status=status, settle_timeout=25)
            job, = call(base, owner, scope + f"/pipelines/{pipeline['id']}/jobs")
            path = f"/{project['path_with_namespace']}/-/pipelines/{pipeline['id']}/tests/suite.json"
            return job['id'], base + path

        def request(page, job):
            id, endpoint = job
            return page.request.get(endpoint, params={'build_ids[]': str(id)}, max_redirects=0)

        def recent(page, job):
            response = request(page, job)
            assert response.ok, response.status
            case, = response.json()['test_cases']
            assert case['status'] == 'failed' and case['name'] == 'fails persistently'
            return case['recent_failures']

        project = fixture(7)
        call(base, owner, project[1] + '/repository/branches', 'POST', {'branch': 'feature', 'ref': 'main'}, 201)
        with ce_browser.browser_context(browser, base, 'desktop') as owning, \
             ce_browser.browser_context(browser, base, 'desktop') as untrusted:
            page, denied = owning.new_page(), untrusted.new_page()
            ce_browser.sign_in(page, owner, base, proxied=False)
            ce_browser.sign_in(denied, outsider, base, proxied=False)
            first = run(project, 'main')
            count_1 = {'count': 1, 'base_branch': 'main'}
            count_2 = {'count': 2, 'base_branch': 'main'}
            wait_for(lambda: recent(page, first) == count_1, 'default-branch failure was not tracked', timeout=40)
            assert request(denied, first).status == 404
            assert recent(page, run(project, 'feature')) == count_1
            second = run(project, 'main')
            wait_for(lambda: recent(page, second) == count_2, 'second default-branch failure was not tracked', timeout=40)
            assert recent(page, first) == count_2
            call(base, owner, project[1] + f'/jobs/{first[0]}/artifacts', 'DELETE', expected=204)
            assert request(page, first).status == 404
            assert recent(page, second) == count_2
            other = fixture(0)
            assert recent(page, run(other, 'main', status='success')) is None


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ce', type=Path, help='Private JSON with fixture owner and outsider credentials for pinned CE')
    parser.add_argument('--runner', type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='stock-junit-history-') as name, sync_playwright() as driver:
        root, env = Path(name), dict(os.environ)
        with target(root, env, args.ce) as (base, owner, outsider), \
             driver.chromium.launch(executable_path=env.get('CHROMIUM')) as browser:
            exercise(root, env, base, owner, outsider, browser, args)
    print('PASS: recent default-branch JUnit failure counts, archive erasure persistence and project isolation')
