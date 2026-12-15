"""Download an authorized Forge artifact through the original GitLab CE job page."""
import argparse
import hashlib
import http.client
import io
import json
from math import ceil
import os
from pathlib import Path
from statistics import median
import tempfile
from time import perf_counter
from urllib.parse import urlsplit
from uuid import uuid4
from zipfile import ZipFile, is_zipfile

from playwright.sync_api import expect, sync_playwright

from ce_conditional_pipeline_browser import MARKER, PIN, ce_browser, forge, git, project, smoke
from ce_forge_job_result import DOCUMENTS, DONOR_MARKER, browser_get, follow_job
from ce_pipeline_forge_result import launch, prepare_refs
from ce_pipeline_gateway_submit import BRANCH, save_binding, signed_in
from ci_deployments import wait_for
from ci_rules import run_job

SUFFIX = '/artifacts/download'
ROUTE = 'forge-job-artifact'
STOCK_FILE = b'stock-archive-proof\n'
FORGE_FILE = b'forge-archive-proof\n'


def archive_rules(file, access=None):
    mode = f'    access: {access}\n' if access else ''
    return (f"    - echo {file.decode().strip()} > proof.txt\n"
            f"  artifacts:\n    paths: [proof.txt]\n{mode}")


def artifact_configs(pilot, donor, label):
    check_marker = f'    - echo {MARKER.decode()}\n'
    assert pilot.count(check_marker) == 1 and "  script: ['echo stock-donor']\n" in donor
    pilot = pilot.replace('  needs: [prepare]\n', '  needs:\n    - job: prepare\n      artifacts: false\n')
    pilot = pilot.replace(check_marker, check_marker + archive_rules(FORGE_FILE))
    pilot = pilot.replace(f"  script: ['echo {MARKER.decode()}']\n", '  script:\n' + check_marker +
                          archive_rules(b'forge-private-archive\n', 'none'))
    donor_marker = f'    - echo {DONOR_MARKER.decode()}\n'
    donor = donor.replace("  script: ['echo stock-donor']\n", '  script:\n' + donor_marker + archive_rules(STOCK_FILE))
    donor += (f"\ndonor-private:\n  tags: ['{label}']\n  script:\n{donor_marker}" +
              archive_rules(b'stock-private-archive\n', 'none'))
    return pilot, donor


def open_archive(page, job_url, artifact_path, expected, route):
    button = page.get_by_test_id('download-artifacts')
    expect(button).to_be_visible(timeout=30000)
    expect(button).to_have_attribute('href', artifact_path)
    with page.expect_download(timeout=30000) as saved:
        button.click()
    download = saved.value
    assert download.failure() is None
    assert urlsplit(download.url).path == artifact_path
    archive = download.path().read_bytes()
    with ZipFile(io.BytesIO(archive)) as file:
        assert file.namelist() == ['proof.txt']
        assert file.read('proof.txt') == expected

    status, headers, repeated = browser_get(page, job_url + SUFFIX)
    assert status == 200 and headers.get('x-forge-web') == route, (status, headers.get('x-forge-web'))
    assert headers['content-disposition'].startswith('attachment') and repeated == archive
    if route == ROUTE:
        assert headers.get('cache-control') == 'no-store' and headers.get('x-content-type-options') == 'nosniff'
    return archive


def denied(page, url, expected):
    status, headers, body = browser_get(page, url)
    assert status in expected, (status, headers.get('x-forge-web'))
    assert headers.get('x-forge-web') != ROUTE and not is_zipfile(io.BytesIO(body))
    return status


def stock_artifacts(page, stock, jobs):
    base = stock['base'] + '/' + stock['path'] + '/-/jobs/'
    allowed, private = jobs['donor-only'], jobs['donor-private']
    url = base + str(allowed['id'])
    response = page.goto(url, wait_until='domcontentloaded')
    assert response.ok and response.headers.get('x-forge-web') == 'gitlab-ce'
    expect(page.get_by_test_id('job-name')).to_contain_text('donor-only')
    archive = open_archive(page, url, urlsplit(url).path + SUFFIX, STOCK_FILE, 'gitlab-ce')

    url = base + str(private['id'])
    response = page.goto(url, wait_until='domcontentloaded')
    assert response.ok and response.headers.get('x-forge-web') == 'gitlab-ce'
    expect(page.get_by_test_id('job-name')).to_contain_text('donor-private')
    expect(page.get_by_test_id('job-log-content')).to_contain_text(DONOR_MARKER.decode())
    expect(page.get_by_test_id('download-artifacts')).to_have_count(0)
    return archive, denied(page, url + SUFFIX, (404,))


def job_html_benchmark(context, port, baseline, url, stock, binding):
    path = urlsplit(url).path
    host = urlsplit(stock['base']).netloc
    session = '; '.join(f"{cookie['name']}={cookie['value']}" for cookie in context.cookies(stock['base']))
    assert session
    headers = {'Cookie': session, 'Host': host, 'Accept': 'text/html'}

    def measure(gateway_port):
        connection = http.client.HTTPConnection('127.0.0.1', gateway_port, timeout=12)
        try:
            start = perf_counter()
            connection.request('GET', path, headers=headers)
            response = connection.getresponse()
            elapsed_ms = (perf_counter() - start) * 1000
            assert response.status == 200 and response.headers['X-Forge-Web'] == 'forge-job-result'
            assert b'id="js-job-page"' in response.read()
            return elapsed_ms
        finally:
            connection.close()

    with ce_browser.gateway(baseline, stock['base'], stock['base'], pipeline_inputs_binding=binding) as (baseline_port, _):
        gateways = (('baseline_gateway', baseline_port), ('candidate_gateway', port))
        times = {name: [] for name, _ in gateways}
        for round_number in range(6):
            for name, gateway_port in (gateways if round_number % 2 == 0 else reversed(gateways)):
                elapsed_ms = measure(gateway_port)
                if round_number:
                    times[name].append(elapsed_ms)
    return {name: {'p50_ms': round(median(values), 2), 'p95_ms': round(sorted(values)[ceil(len(values) * .95) - 1], 2),
                   'samples_ms': [round(value, 2) for value in values]}
            for name, values in times.items()}


def paired(args, owner, root, env, stock, rust, browser):
    assert stock['path'] == rust['path'] and stock['sha'] == rust['sha']
    donor, pilot_sha = prepare_refs(root, *env, stock, rust, customize=artifact_configs)
    run_job(root / 'ce', env[0], stock['base'], owner['token'], stock['id'], 'main', stock['tag'],
            args.runner, {'donor-only', 'donor-private'}, trace_marker=DONOR_MARKER, pipeline_source='api')
    wait_for(lambda: stock['call'](stock['scope'] + f"/pipelines/{donor['id']}")['status'] == 'success',
             'stock artifact pipeline did not reach success')
    ce_jobs = stock['call'](stock['scope'] + f"/pipelines/{donor['id']}/jobs")
    ce_jobs = {row['name']: row for row in ce_jobs}
    assert set(ce_jobs) == {'donor-only', 'donor-private'}

    binding = root / 'binding.json'
    save_binding(binding, {'forge_origin': rust['base'], 'project_path': stock['path'], 'username': owner['username'],
                           'ce_user_id': owner['user_id'], 'ce_project_id': stock['id'],
                           'forge_project_id': rust['id'], 'forge_token': rust['owner']['token'],
                           'submit': {'forge_user_id': rust['call']('/user')['id'], 'ref': BRANCH},
                           'result': {'ce_pipeline_id': donor['id'], 'ce_job_id': ce_jobs['donor-only']['id']}})
    other = stock['call']('/projects', 'POST', {'name': stock['tag'] + '-other', 'visibility': 'private'}, 201)
    try:
        with ce_browser.gateway(args.gateway, owner['base'], owner['base'], pipeline_inputs_binding=binding) as (port, _):
            context, page = signed_in(browser, port, owner)
            try:
                stock_archive, stock_private_status = stock_artifacts(page, stock, ce_jobs)
                pipe, pipeline_url = launch(page, owner, rust, pilot_sha)
                run_job(root / 'forge', env[1], rust['base'], rust['owner']['token'], rust['id'], BRANCH,
                        rust['tag'], args.runner, {'prepare', 'check'}, trace_marker=MARKER, pipeline_source='web')
                rows = rust['call'](rust['scope'] + f"/pipelines/{pipe['id']}/jobs")
                jobs = {job['name']: job for job in rows}
                allowed, private = jobs['check'], jobs['prepare']
                assert all(job['status'] == 'success' and any(a['file_type'] == 'archive' for a in job['artifacts'])
                           for job in (allowed, private))
                job_url, _ = follow_job(page, pipeline_url, allowed)
                archive = open_archive(page, job_url, urlsplit(job_url).path + SUFFIX, FORGE_FILE, ROUTE)
                api_path = '/api/v4' + rust['scope'] + f"/jobs/{allowed['id']}/artifacts"
                status, original = smoke.api(rust['base'], api_path, 'Bearer ' + rust['owner']['token'])
                assert status == 200 and archive == original and stock_archive != archive
                other_url = (owner['base'] + '/' + other['path_with_namespace'] +
                             f"/-/forge-pipelines/{pipe['id']}/jobs/{allowed['id']}")
                denied(page, other_url + SUFFIX, (403, 404))
                primer, = rust['call'](rust['scope'] + '/pipelines?source=api')
                wrong_pipeline = pipeline_url.rsplit('/', 1)[0] + f"/{primer['id']}/jobs/{allowed['id']}"
                denied(page, wrong_pipeline + SUFFIX, (403, 404))

                private_url, replies = follow_job(page, pipeline_url, private)
                summary = replies[urlsplit(private_url).path + '.json'].json()
                assert not (summary.get('artifact') or {}).get('download_path')
                expect(page.get_by_test_id('download-artifacts')).to_have_count(0)
                scoped_private_status = denied(page, private_url + SUFFIX, (404,))
                private_api = '/api/v4' + rust['scope'] + f"/jobs/{private['id']}/artifacts"
                rest_private_status, body = smoke.api(rust['base'], private_api, 'Bearer ' + rust['owner']['token'])
                assert rest_private_status == 403 and not is_zipfile(io.BytesIO(body))
                bench = (job_html_benchmark(context, port, args.baseline_gateway, job_url, stock, binding)
                         if args.benchmark else None)
            finally:
                context.close()
            signed_out = ce_browser.browser_context(browser, owner['base'], 'desktop', port)
            try:
                guest = signed_out.new_page()
                assert guest.goto(owner['base'] + '/users/sign_in', wait_until='domcontentloaded').ok
                denied(guest, job_url + SUFFIX, (403,))
            finally:
                signed_out.close()
    finally:
        stock['call'](f"/projects/{other['id']}", 'DELETE', expected=202)

    report = {'upstream': PIN, 'forge_commit': pilot_sha, 'forge_archive_bytes': len(archive),
              'forge_archive_sha256': hashlib.sha256(archive).hexdigest(), 'stock_archive_bytes': len(stock_archive),
              'original_download_button_produces_forge_rest_bytes': True, 'ordinary_ce_donor_payload_distinct': True,
              'stock_owner_private_http': stock_private_status, 'forge_owner_private_http': scoped_private_status,
              'forge_owner_private_rest_http': rest_private_status,
              'private_download_button_absent_on_both': True, 'wrong_project_pipeline_and_signed_out_denied': True,
              'official_runner_successful_jobs': {'ce': 2, 'forge': 2}}
    if bench:
        with args.baseline_gateway.open('rb') as previous, args.gateway.open('rb') as current:
            baseline_hash = hashlib.file_digest(previous, 'sha256').hexdigest()
            candidate_hash = hashlib.file_digest(current, 'sha256').hexdigest()
        report['benchmark'] = {'job_html_ttfb_ms': bench, 'iterations_per_gateway': 5, 'warmups_per_gateway': 1,
                               'p95_method': 'nearest rank', 'benchmark_route': 'same Forge job HTML with one shared CE session',
                               'client': 'Python http.client over loopback, new connection per request, serial alternating, without asset requests',
                               'baseline_gateway_sha256': baseline_hash, 'candidate_gateway_sha256': candidate_hash,
                               'cpu_max': Path('/sys/fs/cgroup/cpu.max').read_text().strip(),
                               'memory_max': Path('/sys/fs/cgroup/memory.max').read_text().strip()}
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'ce', 'upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--benchmark', action='store_true')
    parser.add_argument('--baseline-gateway', type=Path)
    args = parser.parse_args()
    if args.benchmark and not args.baseline_gateway:
        parser.error('--benchmark requires --baseline-gateway')
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert git(args.upstream, 'diff', 'HEAD', '--', *map(str, DOCUMENTS)) == ''
    owner = json.loads(args.ce.read_text().splitlines()[-1])
    assert urlsplit(owner['base']).hostname == '127.0.0.1'
    label = 'job-artifact-' + uuid4().hex[:8]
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
