"""Follow the original pipeline graph to a scoped Forge job and inspect its Runner log."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_conditional_pipeline_browser import MARKER, MUTATION, PIN, ce_browser, forge, git, project, smoke
from ce_pipeline_forge_result import launch, prepare_refs
from ce_pipeline_gateway_submit import BRANCH, save_binding, signed_in
from ce_schedule_browser import operation
from ci_deployments import wait_for
from ci_rules import run_job

JOB = Path('app/assets/javascripts/ci/job_details/graphql')
DOCUMENTS = [MUTATION, JOB / 'queries/get_job.query.graphql',
             JOB / 'fragments/ci_job.fragment.graphql', JOB / 'fragments/ci_variable.fragment.graphql',
             Path('app/assets/javascripts/graphql_shared/fragments/ci_icon.fragment.graphql')]
DONOR_MARKER = b'stock-donor'


def complete_donor(root, env, stock, donor, runner):
    run_job(root / 'ce', env[0], stock['base'], stock['owner']['token'], stock['id'], 'main', stock['tag'],
            runner, {'donor-only'}, trace_marker=DONOR_MARKER, pipeline_source='api')
    wait_for(lambda: stock['call'](stock['scope'] + f"/pipelines/{donor['id']}")['status'] == 'success',
             'CE donor pipeline did not reach success')
    donor_job, = stock['call'](stock['scope'] + f"/pipelines/{donor['id']}/jobs")
    assert donor_job['name'] == 'donor-only' and donor_job['status'] == 'success'
    return donor_job


def follow_job(page, pipeline_url, row, allow_retry=False):
    url = pipeline_url + f"/jobs/{row['id']}"
    path = urlsplit(url).path
    replies = {}

    def record(response):
        endpoint = urlsplit(response.url).path
        if endpoint in (path + '.json', path + '/trace.json'):
            replies[endpoint] = response
        if operation(response.request) == 'getJob':
            reply_id = response.request.post_data_json['variables']['id']
            replies[reply_id] = response

    page.on('response', record)
    try:
        response = page.goto(pipeline_url, wait_until='domcontentloaded')
        assert response.ok and response.headers.get('x-forge-web') == 'forge-pipeline-result'
        graph_job = page.locator('[data-testid="ci-job-item-content"]:visible').filter(
            has=page.get_by_text(row['name'], exact=True))
        expect(graph_job).to_have_attribute('href', path, timeout=30000)
        with page.expect_response(lambda response: response.request.is_navigation_request()
                                  and urlsplit(response.url).path == path, timeout=30000) as followed:
            graph_job.click()
        document = followed.value
        assert document.status == 200 and document.headers.get('x-forge-web') == 'forge-job-result', (
            document.status, document.headers.get('x-forge-web'))
        assert document.headers.get('cache-control') == 'no-store'
        assert document.headers.get('content-type', '').startswith('text/html')
        page.wait_for_url(url, wait_until='domcontentloaded', timeout=30000)
        expect(page.locator('script[src*="/assets/webpack/pages.projects.jobs.show."]')).to_have_count(1)
        expect(page).to_have_title(re.compile(rf"^{re.escape(row['name'])} \(#{row['id']}\) · Jobs ·"))
        expect(page.get_by_test_id('job-name')).to_contain_text(row['name'], timeout=30000)
        expect(page.get_by_test_id('job-header-content')).to_contain_text('Passed')
        expect(page.get_by_test_id('pipeline-path')).to_have_attribute('href', urlsplit(pipeline_url).path)
        log = page.get_by_test_id('job-log-content')
        expect(log).to_contain_text(MARKER.decode(), timeout=30000)
        expect(log).not_to_contain_text(DONOR_MARKER.decode())
        expect(page.get_by_test_id('job-raw-link-controller')).to_have_attribute('href', path + '/raw')
        if not allow_retry:
            expect(page.get_by_test_id('retry-job-link')).to_have_count(0)
        expect(page.get_by_role('button', name=re.compile('Erase job log'))).to_have_count(0)
        expect(page.locator('main a[href*="/-/jobs/"]')).to_have_count(0)
    finally:
        page.remove_listener('response', record)
    return url, replies


def browser_get(page, url, accept='*/*'):
    # Evaluate in Chromium so the request shares its proxy and current session.
    response = page.evaluate('''async ({ url, accept }) => {
      const result = await fetch(url, { redirect: 'manual', headers: { Accept: accept } });
      return { status: result.status, headers: Object.fromEntries(result.headers),
               bytes: Array.from(new Uint8Array(await result.arrayBuffer())) };
    }''', {'url': url, 'accept': accept})
    return response['status'], response['headers'], bytes(response['bytes'])


def verify_replies(page, url, replies, pipe, row, stock, rust):
    path = urlsplit(url).path
    expected = {path + '.json': 'forge-job-details', path + '/trace.json': 'forge-job-trace'}
    for uid in (f"gid://gitlab/Ci::Build/{row['id']}", f"gid://gitlab/CommitStatus/{row['id']}"):
        if uid in replies:
            expected[uid] = 'forge-job-result-graphql'
    assert f"gid://gitlab/Ci::Build/{row['id']}" in expected, replies.keys()
    for key, marker in expected.items():
        response = replies[key]
        assert response.status == 200 and response.headers.get('x-forge-web') == marker, (
            key, response.status, response.headers.get('x-forge-web'))
        assert response.headers.get('cache-control') == 'no-store'
        if marker == 'forge-job-result-graphql':
            request = response.request.post_data_json
            assert request['variables'] == {'fullPath': stock['path'], 'id': key}
            result = response.json()
            assert not result.get('errors'), result
            job = result['data']['project']['job']
            assert job['id'] == f"gid://gitlab/Ci::Build/{row['id']}" and job['__typename'] == 'CiJob'
            assert job['name'] == row['name'] and job['detailedStatus']['detailsPath'] == path
    job = replies[path + '.json'].json()
    assert job['id'] == row['id'] and job['name'] == row['name'] and job['complete'] is True
    assert job['pipeline']['id'] == pipe['id'] and job['pipeline']['path'] == path.rsplit('/jobs/', 1)[0]
    assert job['status']['group'] == 'success' and job['raw_path'] == path + '/raw'
    assert all(not job.get(key) for key in ('retry_path', 'cancel_path', 'erase_path', 'terminal_path'))
    trace = replies[path + '/trace.json'].json()
    assert trace['id'] == row['id'] and trace['status'] == 'success' and trace['complete'] is True
    assert trace['append'] is False and not trace['truncated']
    offsets = [line['offset'] for line in trace['lines']]
    assert offsets == sorted(set(offsets))
    rendered = '\n'.join(''.join(chunk['text'] for chunk in line['content']) for line in trace['lines'])
    assert MARKER.decode() in rendered and DONOR_MARKER.decode() not in rendered

    status, headers, raw = browser_get(page, url + '/raw')
    assert status == 200 and headers.get('x-forge-web') == 'forge-job-raw', (status, headers.get('x-forge-web'))
    assert headers.get('cache-control') == 'no-store' and headers['content-type'].startswith('text/plain')
    code, expected_raw = smoke.api(rust['base'], '/api/v4' + rust['scope'] + f"/jobs/{row['id']}/trace",
                                   'Bearer ' + rust['owner']['token'])
    assert code == 200 and MARKER in expected_raw and DONOR_MARKER not in expected_raw
    assert raw == expected_raw
    return {'raw_bytes': len(expected_raw), 'raw_sha256': hashlib.sha256(expected_raw).hexdigest(),
            'original_job_graphql_gid_kinds': sorted(key.split('/')[3] for key in expected if key.startswith('gid:'))}


def verify_stock(page, stock, donor, donor_job):
    url = stock['base'] + '/' + stock['path'] + f"/-/jobs/{donor_job['id']}"
    response = page.goto(url, wait_until='domcontentloaded')
    assert response.ok and response.headers.get('x-forge-web') == 'gitlab-ce'
    expect(page.get_by_test_id('job-name')).to_contain_text('donor-only', timeout=30000)
    log = page.get_by_test_id('job-log-content')
    expect(log).to_contain_text(DONOR_MARKER.decode(), timeout=30000)
    expect(log).not_to_contain_text(MARKER.decode())
    old, = stock['call'](stock['scope'] + '/pipelines')
    assert old['id'] == donor['id'] and old['status'] == 'success' and old['source'] == 'api'


def denied(page, url):
    for suffix in ('', '.json', '/trace.json', '/raw'):
        status, headers, body = browser_get(page, url + suffix, 'text/html' if not suffix else '*/*')
        assert status in (403, 404), (suffix, status, headers.get('x-forge-web'))
        assert not headers.get('x-forge-web', '').startswith('forge-job-')
        assert MARKER not in body and DONOR_MARKER not in body


def paired(args, owner, root, env, stock, rust, browser):
    assert stock['path'] == rust['path'] and stock['sha'] == rust['sha']
    donor, pilot_sha = prepare_refs(root, *env, stock, rust)
    donor_job = complete_donor(root, env, stock, donor, args.runner)
    binding = root / 'binding.json'
    actor = rust['call']('/user')
    save_binding(binding, {'forge_origin': rust['base'], 'project_path': stock['path'], 'username': owner['username'],
                           'ce_user_id': owner['user_id'], 'ce_project_id': stock['id'],
                           'forge_project_id': rust['id'], 'forge_token': rust['owner']['token'],
                           'submit': {'forge_user_id': actor['id'], 'ref': BRANCH},
                           'result': {'ce_pipeline_id': donor['id'], 'ce_job_id': donor_job['id']}})
    other = stock['call']('/projects', 'POST', {'name': stock['tag'] + '-other', 'visibility': 'private'}, 201)
    try:
        with ce_browser.gateway(args.gateway, owner['base'], owner['base'], pipeline_inputs_binding=binding) as (port, _):
            context, page = signed_in(browser, port, owner)
            try:
                pipe, pipeline_url = launch(page, owner, rust, pilot_sha)
                run_job(root / 'forge', env[1], rust['base'], rust['owner']['token'], rust['id'], BRANCH,
                        rust['tag'], args.runner, {'prepare', 'check'}, trace_marker=MARKER, pipeline_source='web')
                jobs = rust['call'](rust['scope'] + f"/pipelines/{pipe['id']}/jobs")
                row = next(job for job in jobs if job['name'] == 'check')
                assert row['status'] == 'success' and row['id'] != donor_job['id']
                url, replies = follow_job(page, pipeline_url, row)
                evidence = verify_replies(page, url, replies, pipe, row, stock, rust)
                assert urlsplit(url).path.endswith(f"/jobs/{row['id']}")
                wrong_project = (owner['base'] + '/' + other['path_with_namespace'] +
                                 f"/-/forge-pipelines/{pipe['id']}/jobs/{row['id']}")
                denied(page, wrong_project)
                primer, = rust['call'](rust['scope'] + '/pipelines?source=api')
                foreign_job, = rust['call'](rust['scope'] + f"/pipelines/{primer['id']}/jobs")
                denied(page, pipeline_url + f"/jobs/{foreign_job['id']}")
                verify_stock(page, stock, donor, donor_job)
            finally:
                context.close()
            signed_out = ce_browser.browser_context(browser, owner['base'], 'desktop', port)
            try:
                guest = signed_out.new_page()
                response = guest.goto(owner['base'] + '/users/sign_in', wait_until='domcontentloaded')
                assert response.ok and response.headers.get('x-forge-web') == 'gitlab-ce'
                denied(guest, url)
            finally:
                signed_out.close()
    finally:
        stock['call'](f"/projects/{other['id']}", 'DELETE', expected=202)
    return evidence | {'upstream': PIN, 'forge_commit': pilot_sha, 'original_stock_job_app': True,
                       'actual_click_from_forge_pipeline_graph': True,
                       'official_runner_successful_jobs': {'forge': 2, 'ce': 1},
                       'scoped_trace_and_raw_exclude_donor_job': True, 'ordinary_ce_donor_unchanged': True,
                       'job_from_other_pipeline_wrong_project_and_signed_out_denied': True,
                       'job_mutation_controls_absent': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'ce', 'upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert git(args.upstream, 'diff', 'HEAD', '--', *map(str, DOCUMENTS)) == ''
    owner = json.loads(args.ce.read_text().splitlines()[-1])
    assert urlsplit(owner['base']).hostname == '127.0.0.1'
    label = 'job-result-' + uuid4().hex[:8]
    env = os.environ.copy(), os.environ.copy()
    with tempfile.TemporaryDirectory() as temporary, sync_playwright() as driver:
        root = Path(temporary)
        ce_root, forge_root = root / 'ce', root / 'forge'
        ce_root.mkdir()
        forge_root.mkdir()
        with (project(ce_root, env[0], owner['base'], owner, label) as stock,
              forge(forge_root, env[1], owner['username']) as (base, actor),
              project(forge_root, env[1], base, actor, label) as rust,
              driver.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser):
            result = paired(args, owner, root, env, stock, rust, browser)
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
