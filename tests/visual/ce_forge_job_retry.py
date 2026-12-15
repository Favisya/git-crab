"""Run the original job retry control against stock CE and a scoped Forge job."""
import argparse
import hashlib
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import re
import tempfile
from urllib.parse import parse_qs, urlencode, urljoin, urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_conditional_pipeline_browser import MARKER, PIN, ce_browser, forge, git, project
from ce_forge_job_result import DOCUMENTS, DONOR_MARKER, browser_get, follow_job
from ce_pipeline_forge_result import launch, prepare_refs
from ce_pipeline_gateway_submit import BRANCH, save_binding, signed_in
from ci_deployments import wait_for
from ci_rules import run_job

RESULT = 'forge-job-retry'
ORIGINAL = [*DOCUMENTS, *(Path('app/assets/javascripts/ci/job_details/components/sidebar') / name for name in
                        ('sidebar_header.vue', 'job_sidebar_retry_button.vue'))]
LOG_ATTEMPT_ID = '''    - printf 'attempt-id=%s\\n' "$CI_JOB_ID"\n'''


def retry_configs(pilot, donor, _label):
    marker = f'    - echo {MARKER.decode()}\n'
    assert pilot.count(marker) == 1 and "  script: ['echo stock-donor']\n" in donor
    return (pilot.replace(marker, LOG_ATTEMPT_ID + marker),
            donor.replace("  script: ['echo stock-donor']\n", '  script:\n' + LOG_ATTEMPT_ID +
                          f'    - echo {DONOR_MARKER.decode()}\n'))


def raw_trace(page, job_url, attempt_id):
    status, _, body = browser_get(page, job_url + '/raw')
    assert status == 200 and f'attempt-id={attempt_id}'.encode() in body
    return body


def click_retry(page, url):
    button = page.get_by_test_id('retry-job-link')
    expect(button).to_have_text('Retry', timeout=30000)
    retry_path = urlsplit(url).path + '/retry'
    expect(button).to_have_attribute('href', retry_path)
    expect(button).to_have_attribute('data-method', 'post')
    with page.expect_response(lambda response: response.request.method == 'POST' and
                              urlsplit(response.url).path == retry_path, timeout=30000) as posted:
        button.click()
    return posted.value


def submit(page, origin, url, route):
    response = click_retry(page, url)
    assert response.status == 302 and response.headers.get('x-forge-web') == route, (
        response.status, response.headers.get('x-forge-web'))
    request = response.request
    headers = request.all_headers()
    form = parse_qs(request.post_data or '', keep_blank_values=True)
    target = urljoin(origin, response.headers['location'])
    assert target.startswith(origin + urlsplit(url).path.rsplit('/', 1)[0] + '/')
    assert target != url
    page.wait_for_url(target, wait_until='domcontentloaded')
    evidence = {'method': request.method, 'status': response.status,
                'content_type': headers.get('content-type', '').split(';', 1)[0],
                'form_fields': sorted(form), 'csrf_form_value_present': bool(form.get('authenticity_token', [''])[0]),
                'csrf_header_present': 'x-csrf-token' in headers, 'cookie_present': 'cookie' in headers,
                'origin_same_as_ce': headers.get('origin') == origin,
                'referer_same_as_job': headers.get('referer') == url,
                'navigation_request': request.is_navigation_request()}
    assert evidence['csrf_form_value_present'] and evidence['cookie_present'], evidence
    return target, evidence


def retry_and_complete(page, args, root, env, actor, fixture, pipe, first, first_url, marker, route):
    origin = actor['base']
    old_raw = raw_trace(page, first_url, first['id'])
    target, transport = submit(page, origin, first_url, route)
    new_id = int(urlsplit(target).path.rsplit('/', 1)[1])
    assert first['id'] != new_id
    scope = fixture['scope']
    job = fixture['call'](scope + f'/jobs/{new_id}')
    assert job['status'] in ('created', 'pending', 'running'), job['status']
    assert job['pipeline']['id'] == pipe['id'] and job['name'] == first['name'], job
    first_status = job['status']
    expect(page.get_by_test_id('job-name')).to_contain_text(first['name'], timeout=30000)
    expect(page.get_by_test_id('job-header-content')).to_contain_text(re.compile(r'Created|Pending|Running'))
    expect(page.get_by_test_id('retry-job-link')).to_have_count(0)
    run_job(root, env, fixture['base'], fixture['owner']['token'], fixture['id'], pipe['ref'], fixture['tag'],
            args.runner, trace_marker=marker, pipeline_source=pipe['source'])
    wait_for(lambda: fixture['call'](scope + f'/jobs/{new_id}')['status'] == 'success',
             'new attempt did not complete with the official Runner')
    response = page.reload(wait_until='domcontentloaded')
    page_route = 'forge-job-result' if route == RESULT else 'gitlab-ce'
    assert response.status == 200 and response.headers.get('x-forge-web') == page_route
    expect(page.get_by_test_id('job-name')).to_contain_text(first['name'])
    expect(page.get_by_test_id('job-header-content')).to_contain_text('Passed')
    expect(page.get_by_test_id('job-log-content')).to_contain_text(f'attempt-id={new_id}')
    assert raw_trace(page, target, new_id) != old_raw
    assert raw_trace(page, first_url, first['id']) == old_raw
    history = fixture['call'](scope + f"/pipelines/{pipe['id']}/jobs?include_retried=true")
    assert {row['id'] for row in history if row['name'] == first['name']} == {first['id'], new_id}
    return {'transport': transport, 'initial_status': first_status, 'same_pipeline_new_attempt': True,
            'new_attempt_completed_and_rendered': True, 'original_attempt_raw_sha256': hashlib.sha256(old_raw).hexdigest()}


def signed_out_deny(browser, owner, port, retry_url):
    context = ce_browser.browser_context(browser, owner['base'], 'desktop', port)
    try:
        page = context.new_page()
        assert page.goto(owner['base'] + '/users/sign_in', wait_until='domcontentloaded').ok
        result = page.evaluate('''async url => {
          const response = await fetch(url, { method: 'POST', redirect: 'manual', body: new URLSearchParams() });
          return { code: response.status, route: response.headers.get('x-forge-web') };
        }''', retry_url)
        assert result == {'code': 403, 'route': None}, result
    finally:
        context.close()


def rejected_retry(page, url):
    response = click_retry(page, url)
    assert (response.status, response.headers.get('x-forge-web')) == (403, None)
    assert page.goto(url, wait_until='domcontentloaded').ok


def wrong_origin_deny(page, port, url):
    csrf = page.locator('meta[name="csrf-token"]').get_attribute('content')
    cookie = '; '.join(item['name'] + '=' + item['value'] for item in page.context.cookies([url]))
    assert csrf and cookie
    session = HTTPConnection('127.0.0.1', port, timeout=10)
    try:
        session.request('POST', url + '/retry', urlencode({'_method': 'post', 'authenticity_token': csrf}), {
            'Content-Type': 'application/x-www-form-urlencoded', 'Cookie': cookie, 'Host': urlsplit(url).netloc,
            'Origin': 'http://127.0.0.1:1', 'Referer': url,
        })
        response = session.getresponse()
        assert (response.status, response.getheader('x-forge-web')) == (403, None)
    finally:
        session.close()


def protecting_ce_branch_denies_retry(page, url, stock):
    protected = stock['scope'] + '/protected_branches'
    branch = stock['scope'] + '/repository/branches/' + BRANCH
    stock['call'](protected, 'POST', {'name': BRANCH, 'push_access_level': 40, 'merge_access_level': 40}, 201)
    try:
        wait_for(lambda: stock['call'](branch)['protected'], 'CE branch protection was not visible')
        rejected_retry(page, url)
    finally:
        stock['call'](protected + '/' + BRANCH, 'DELETE', expected=204)
        wait_for(lambda: not stock['call'](branch)['protected'], 'CE branch protection was not cleared')


def paired(args, owner, root, env, stock, rust, browser):
    assert stock['path'] == rust['path'] and stock['sha'] == rust['sha']
    donor, pilot_sha = prepare_refs(root, *env, stock, rust, customize=retry_configs)
    run_job(root / 'ce', env[0], stock['base'], owner['token'], stock['id'], 'main', stock['tag'],
            args.runner, {'donor-only'}, trace_marker=DONOR_MARKER, pipeline_source='api')
    donor_job, = stock['call'](stock['scope'] + f"/pipelines/{donor['id']}/jobs")
    assert donor_job['status'] == 'success'

    binding = root / 'binding.json'
    save_binding(binding, {'forge_origin': rust['base'], 'project_path': stock['path'], 'username': owner['username'],
                           'ce_user_id': owner['user_id'], 'ce_project_id': stock['id'],
                           'forge_project_id': rust['id'], 'forge_token': rust['owner']['token'],
                           'submit': {'forge_user_id': rust['call']('/user')['id'], 'ref': BRANCH},
                           'result': {'ce_pipeline_id': donor['id'], 'ce_job_id': donor_job['id'], 'retry_jobs': True}})
    with ce_browser.gateway(args.gateway, owner['base'], owner['base'], pipeline_inputs_binding=binding) as (port, _):
        context, page = signed_in(browser, port, owner)
        try:
            donor_url = owner['base'] + '/' + stock['path'] + f"/-/jobs/{donor_job['id']}"
            assert page.goto(donor_url, wait_until='domcontentloaded').ok
            stock_result = retry_and_complete(page, args, root / 'ce', env[0], owner, stock, donor, donor_job,
                                              donor_url, DONOR_MARKER, 'gitlab-ce')
            pipe, pipe_url = launch(page, owner, rust, pilot_sha)
            run_job(root / 'forge', env[1], rust['base'], rust['owner']['token'], rust['id'], BRANCH,
                    rust['tag'], args.runner, {'prepare', 'check'}, trace_marker=MARKER, pipeline_source='web')
            history_path = rust['scope'] + f"/pipelines/{pipe['id']}/jobs?include_retried=true"
            original, = (row for row in rust['call'](history_path) if row['name'] == 'check')
            url, _ = follow_job(page, pipe_url, original, allow_retry=True)
            signed_out_deny(browser, owner, port, url + '/retry')
            assert {row['id'] for row in rust['call'](history_path) if row['name'] == 'check'} == {original['id']}
            wrong_origin_deny(page, port, url)
            assert {row['id'] for row in rust['call'](history_path) if row['name'] == 'check'} == {original['id']}
            protecting_ce_branch_denies_retry(page, url, stock)
            assert {row['id'] for row in rust['call'](history_path) if row['name'] == 'check'} == {original['id']}
            forge_result = retry_and_complete(page, args, root / 'forge', env[1], owner, rust, pipe, original,
                                              url, MARKER, RESULT)
            assert forge_result['transport'] == stock_result['transport'], (forge_result, stock_result)
            stock_attempts = stock['call'](stock['scope'] + f"/pipelines/{donor['id']}/jobs?include_retried=true")
            assert len(stock_attempts) == 2 and all(row['status'] == 'success' for row in stock_attempts)
        finally:
            context.close()
    return {'ce': stock_result, 'forge': forge_result, 'upstream': PIN, 'forge_commit': pilot_sha,
            'official_runner_successful_jobs': {'ce': 2, 'forge': 3}, 'signed_out_post_did_not_create_attempt': True,
            'wrong_origin_post_did_not_create_attempt': True, 'protected_ce_ref_post_did_not_create_attempt': True,
            'stock_donor_had_no_extra_attempt_from_forge_retry': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'ce', 'upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert git(args.upstream, 'diff', 'HEAD', '--', *map(str, ORIGINAL)) == ''
    owner = json.loads(args.ce.read_text().splitlines()[-1])
    assert urlsplit(owner['base']).hostname == '127.0.0.1'
    label = 'job-retry-' + uuid4().hex[:8]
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
