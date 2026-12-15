"""Cancel a pending job using the original GitLab CE sidebar."""
import argparse
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import parse_qs, urljoin, urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_conditional_pipeline_browser import MARKER, PIN, ce_browser, forge, git, project
from ce_forge_job_result import DOCUMENTS, complete_donor
from ce_forge_job_retry import signed_out_deny
from ce_pipeline_forge_result import launch, prepare_refs
from ce_pipeline_gateway_submit import BRANCH, run_form, save_binding, signed_in
from ci_deployments import wait_for
from ci_rules import run_job

CANCEL_ROUTE = 'forge-job-cancel'
ORIGINAL = [*DOCUMENTS, Path('app/assets/javascripts/ci/job_details/components/sidebar/sidebar_header.vue'),
            Path('app/serializers/ci/job_entity.rb'), Path('app/controllers/projects/jobs_controller.rb')]


def pending_job(fixture, pipe):
    jobs_path = fixture['scope'] + f"/pipelines/{pipe['id']}/jobs"

    def find_job():
        jobs = fixture['call'](jobs_path)
        return next((job for job in jobs if job['name'] == 'check' and job['status'] == 'pending'), None)

    wait_for(find_job, 'target job did not become pending')
    job = find_job()
    assert job and job['pipeline']['id'] == pipe['id']
    assert job['started_at'] is None and job['runner'] is None
    return job


def open_job(page, url, job, route):
    response = page.goto(url, wait_until='domcontentloaded')
    assert (response.status, response.headers.get('x-forge-web')) == (200, route)
    expect(page.locator('script[src*="/assets/webpack/pages.projects.jobs.show."]')).to_have_count(1)
    expect(page.get_by_test_id('job-name')).to_contain_text(job['name'], timeout=30000)
    expect(page.get_by_test_id('job-header-content')).to_contain_text('Pending')
    button = page.get_by_test_id('cancel-button')
    expect(button).to_have_text('Cancel')
    expect(button).to_have_attribute('data-method', 'post')
    href = button.get_attribute('href')
    parsed = urlsplit(urljoin(url, href))
    assert parsed.path == urlsplit(url).path + '/cancel'
    assert parse_qs(parsed.query) == {'continue[to]': [urlsplit(url).path]}
    return parsed.geturl()


def cancel(page, fixture, pipe, job, url, cancel_url, result_route, job_route):
    origin = urlsplit(url)._replace(path='', query='', fragment='').geturl()
    cancel_path = urlsplit(cancel_url).path
    with page.expect_response(lambda response: response.request.method == 'POST' and
                              urlsplit(response.url).path == cancel_path,
                              timeout=30000) as posted:
        page.get_by_test_id('cancel-button').click()
    response = posted.value
    assert (response.status, response.headers.get('x-forge-web')) == (302, result_route)
    request = response.request
    headers = request.all_headers()
    form = parse_qs(request.post_data or '', keep_blank_values=True)
    assert parse_qs(urlsplit(request.url).query) == {'continue[to]': [urlsplit(url).path]}
    continuation = urljoin(origin, response.headers['location'])
    assert continuation == url
    page.wait_for_url(url, wait_until='domcontentloaded')
    job_api = fixture['scope'] + f"/jobs/{job['id']}"
    wait_for(lambda: fixture['call'](job_api)['status'] == 'canceled', 'job did not become canceled')
    result = fixture['call'](job_api)
    assert result['pipeline']['id'] == pipe['id'] and result['name'] == job['name']
    assert result['started_at'] is None and result['runner'] is None
    expect(page.get_by_test_id('job-header-content')).to_contain_text('Canceled')
    expect(page.get_by_test_id('cancel-button')).to_have_count(0)
    reloaded = page.reload(wait_until='domcontentloaded')
    assert (reloaded.status, reloaded.headers.get('x-forge-web')) == (200, job_route)
    expect(page.get_by_test_id('job-header-content')).to_contain_text('Canceled')
    assert form.get('_method') == ['post'] and form.get('authenticity_token', [''])[0]
    return {'initial_job_status': 'pending', 'final_job_status': 'canceled',
            'same_pipeline_and_job': True, 'canceled_state_survived_reload': True,
            'runner_never_claimed_target': True, 'transport': {'method': request.method, 'status': response.status,
                'content_type': headers.get('content-type', '').split(';', 1)[0], 'form_fields': sorted(form),
                'csrf_form_value_present': True, 'csrf_header_present': 'x-csrf-token' in headers,
                'cookie_present': 'cookie' in headers, 'origin_same_as_ce': headers.get('origin') == origin,
                'referer_same_as_job': headers.get('referer') == url, 'continue_matches_job': True,
                'location_matches_job': True, 'navigation_request': request.is_navigation_request()}}


def complete_prepare(root, env, fixture, runner):
    run_job(root, env, fixture['base'], fixture['owner']['token'], fixture['id'], BRANCH, fixture['tag'],
            runner, {'prepare'}, trace_marker=MARKER, pipeline_source='web')


def paired(args, owner, root, env, stock, rust, browser):
    assert stock['path'] == rust['path'] and stock['sha'] == rust['sha']
    donor, pilot_sha = prepare_refs(root, *env, stock, rust)
    donor_job = complete_donor(root, env, stock, donor, args.runner)
    base = owner['base']
    with ce_browser.gateway(args.gateway, base, base) as (port, _):
        context, page = signed_in(browser, port, owner)
        try:
            run_form(page, owner, stock | {'sha': pilot_sha}, False)
            ce_pipe, = stock['call'](stock['scope'] + '/pipelines?source=web')
            complete_prepare(root / 'ce', env[0], stock, args.runner)
            ce_job = pending_job(stock, ce_pipe)
            ce_url = base + '/' + stock['path'] + f"/-/jobs/{ce_job['id']}"
            ce_cancel = open_job(page, ce_url, ce_job, 'gitlab-ce')
            ce_result = cancel(page, stock, ce_pipe, ce_job, ce_url, ce_cancel, 'gitlab-ce', 'gitlab-ce')
        finally:
            context.close()

    binding = root / 'binding.json'
    save_binding(binding, {'forge_origin': rust['base'], 'project_path': stock['path'], 'username': owner['username'],
                           'ce_user_id': owner['user_id'], 'ce_project_id': stock['id'],
                           'forge_project_id': rust['id'], 'forge_token': rust['owner']['token'],
                           'submit': {'forge_user_id': rust['call']('/user')['id'], 'ref': BRANCH},
                           'result': {'ce_pipeline_id': donor['id'], 'ce_job_id': donor_job['id'], 'cancel_jobs': True}})
    with ce_browser.gateway(args.gateway, base, base, pipeline_inputs_binding=binding) as (port, _):
        context, page = signed_in(browser, port, owner)
        try:
            pipe, pipe_url = launch(page, owner, rust, pilot_sha)
            complete_prepare(root / 'forge', env[1], rust, args.runner)
            job = pending_job(rust, pipe)
            url = pipe_url + f"/jobs/{job['id']}"
            cancel_url = open_job(page, url, job, 'forge-job-result')
            signed_out_deny(browser, owner, port, cancel_url)
            assert pending_job(rust, pipe)['id'] == job['id']
            result = cancel(page, rust, pipe, job, url, cancel_url, CANCEL_ROUTE, 'forge-job-result')
            assert result['transport'] == ce_result['transport'], (result, ce_result)
        finally:
            context.close()

    stock_job = stock['call'](stock['scope'] + f"/jobs/{donor_job['id']}")
    assert stock_job['status'] == 'success' and stock_job['pipeline']['id'] == donor['id']
    return {'ce': ce_result, 'forge': result, 'upstream': PIN, 'forge_commit': pilot_sha,
            'official_runner_successful_jobs': {'ce': 2, 'forge': 1},
            'donor_unchanged': True, 'signed_out_request_left_pending': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'ce', 'upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert git(args.upstream, 'diff', 'HEAD', '--', *map(str, ORIGINAL)) == ''
    owner = json.loads(args.ce.read_text().splitlines()[-1])
    assert urlsplit(owner['base']).hostname == '127.0.0.1'
    label = 'job-cancel-' + uuid4().hex[:8]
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
