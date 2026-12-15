"""Compare formatted official Runner logs in the original CE job viewer."""
import argparse
import json
import os
from pathlib import Path
import re
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_conditional_pipeline_browser import MARKER, PIN, ce_browser, forge, git, project
from ce_forge_job_result import DOCUMENTS, DONOR_MARKER, browser_get, follow_job
from ce_pipeline_forge_result import launch, prepare_refs
from ce_pipeline_gateway_submit import BRANCH, save_binding, signed_in
from ci_deployments import wait_for
from ci_rules import run_job

HEADER = 'Parity fold – 测试'
GREEN = 'Green ✓'
CONTINUED = 'Continued green é then Blue Ω'
QUIET_HEADER = 'Parity no duration'
QUIET_BODY = 'Keep plain line λ'
OUTSIDE = 'Outside Ω'
TRACE_LINES = {HEADER, GREEN, CONTINUED, QUIET_HEADER, QUIET_BODY, OUTSIDE}
LOG_VIEW = Path('app/assets/javascripts/ci/job_details/components/log')
ORIGINAL = [*DOCUMENTS, LOG_VIEW / 'log.vue', LOG_VIEW / 'line.vue', LOG_VIEW / 'line_header.vue',
            Path('app/assets/stylesheets/page_bundles/xterm.scss')]
RAW_SECTION = re.compile(rb'section_(start|end):[0-9]+:([a-zA-Z0-9_.-]+)(?:\[[^\]\r\n]+\])?\r\x1b\[0K')
RAW_TIMESTAMP = re.compile(rb'^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{6}Z [0-9a-fA-F]{2}[EO][+ ]')
CONTROL_SEQUENCE = re.compile(rb'\x1b\[[0-?]*[ -/]*[@-~]')
SCRIPT = r"""    - |
      printf '\033[0Ksection_start:1710000000:parity_fold[collapsed=true]\r\033[0K\033[1;36mParity fold – 测试\033[0m\n'
      printf '\033[1;32mGreen ✓\nContinued green é\033[0m then \033[34mBlue Ω\033[0m\n'
      printf '\033[0Ksection_end:1710000007:parity_fold\r\033[0K\n'
      printf '\033[0Ksection_start:1710000010:parity_quiet[hide_duration=true]\r\033[0KParity no duration\n'
      printf 'Keep plain line λ\n'
      printf '\033[0Ksection_end:1710000013:parity_quiet\r\033[0K\n'
      printf 'Outside Ω\n'
"""


def formatted_configs(pilot, donor, _label):
    marker = f'    - echo {MARKER.decode()}\n'
    assert pilot.count(marker) == 1 and "  script: ['echo stock-donor']\n" in donor
    return (pilot.replace(marker, SCRIPT + marker),
            donor.replace("  script: ['echo stock-donor']\n", '  script:\n' + SCRIPT +
                          f'    - echo {DONOR_MARKER.decode()}\n'))


def trace_contract(trace, job_id):
    assert trace['id'] == job_id and trace['status'] == 'success' and trace['complete'] is True
    assert trace['append'] is False and trace['truncated'] is False and trace['offset'] == 0
    assert trace['size'] == trace['total'] and trace['total'] > 0
    lines = trace['lines']
    offsets = [line['offset'] for line in lines]
    assert offsets == sorted(set(offsets)) and offsets[-1] <= trace['total']
    selected, stage_sections = [], []
    for line in lines:
        text = ''.join(segment['text'] for segment in line['content'])
        section = line.get('section', '')
        if line.get('section_header') and not section.startswith('parity-'):
            stage_sections.append(section)
        if text in TRACE_LINES or (section.startswith('parity-') and line.get('section_footer')):
            timestamp = line.get('timestamp')
            if timestamp or text in TRACE_LINES:
                assert isinstance(timestamp, str) and re.fullmatch(
                    r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{6}Z', timestamp), timestamp
            row = {key: value for key, value in line.items() if key not in ('offset', 'timestamp')}
            selected.append(row | {'runner_timestamp_present': bool(timestamp)})
    assert [line['section'] for line in selected if line.get('section_header')] == ['parity-fold', 'parity-quiet']
    assert len(selected) == 8, selected
    assert {'prepare-executor', 'step-script', 'cleanup-file-variables'} <= set(stage_sections), stage_sections
    return {'normalized_trace_lines': selected, 'runner_stage_sections': stage_sections}


def capture_inventory(path, name, page, raw_url, trace):
    status, _, raw = browser_get(page, raw_url)
    assert status == 200
    markers = []
    for marker in RAW_SECTION.finditer(raw):
        offset = marker.start()
        prefix = raw[raw.rfind(b'\n', 0, offset) + 1:offset]
        match = RAW_TIMESTAMP.match(prefix)
        without_time = prefix[match.end():] if match else prefix
        end = raw.find(b'\n', marker.end())
        after = raw[marker.end():end if end != -1 else len(raw)]
        next_prefix = RAW_TIMESTAMP.match(raw[end + 1:end + 33]) if end != -1 else None
        prefix_codes = [code.decode() for code in CONTROL_SEQUENCE.findall(without_time)]
        markers.append({'kind': marker[1].decode(), 'name': marker[2].decode(), 'byte_offset': offset,
                        'prefix_timestamp': bool(match), 'prefix_escape_codes': prefix_codes,
                        'prefix_text_bytes': len(CONTROL_SEQUENCE.sub(b'', without_time)),
                        'marker_line_text_bytes': len(CONTROL_SEQUENCE.sub(b'', after).rstrip(b'\r')),
                        'next_line_continues': bool(next_prefix and next_prefix[0].endswith(b'+'))})
    parsed = [{key: row[key] for key in ('section', 'offset', 'section_header', 'section_footer') if key in row}
              for row in trace['lines'] if row.get('section_header') or row.get('section_footer')]
    record = {'bytes': len(raw), 'raw_sections': markers, 'trace_sections': parsed}
    previous = json.loads(path.read_text()) if path.exists() else {}
    path.write_text(json.dumps(previous | {name: record}, indent=2, sort_keys=True) + '\n')


def inspect_log(page):
    log = page.get_by_test_id('job-log-content')
    expect(log.get_by_text(OUTSIDE, exact=True)).to_be_visible(timeout=30000)
    header = log.get_by_role('button', name=re.compile(re.escape(HEADER)))
    quiet = log.get_by_role('button', name=re.compile(re.escape(QUIET_HEADER)))
    executor = log.get_by_role('button', name=re.compile(r'Preparing the "shell" executor'))
    expect(header).to_be_visible()
    expect(quiet).to_be_visible()
    expect(executor).to_be_visible()
    cyan = header.locator('.term-fg-cyan.term-bold')
    expect(cyan).to_have_text(HEADER)
    expect(header.get_by_text('00:07', exact=True)).to_be_visible()
    expect(quiet.get_by_text('00:03', exact=True)).to_have_count(0)
    expect(log.get_by_text(QUIET_BODY, exact=True)).to_be_visible()
    body = log.get_by_text(GREEN, exact=True)
    expect(body).to_have_count(0)

    # The pinned CE section header is a div with role=button and a nested
    # permalink. It is named but does not participate in keyboard traversal.
    keyboard = header.evaluate('''header => {
      header.focus();
      return { tabIndex: header.getAttribute('tabindex'), focused: document.activeElement === header,
               expanded: header.getAttribute('aria-expanded') };
    }''')
    assert keyboard == {'tabIndex': None, 'focused': False, 'expanded': None}, keyboard
    page.keyboard.press('Enter')
    expect(body).to_have_count(0)
    header.click()
    expect(body).to_be_visible()
    continued = log.locator('.term-fg-green.term-bold').filter(has_text=re.compile(r'^Continued green é$'))
    blue = log.locator('.term-fg-blue').filter(has_text=re.compile(r'^Blue Ω$'))
    expect(continued).to_be_visible()
    expect(blue).to_be_visible()
    colors = {color: element.evaluate('span => getComputedStyle(span).color') for color, element in
              [('cyan', cyan), ('green', body), ('blue', blue), ('unstyled', log.get_by_text(OUTSIDE, exact=True))]}
    assert len(set(colors.values())) == 4, colors
    assert continued.evaluate('span => getComputedStyle(span).color') == colors['green']
    header.click()
    expect(body).to_have_count(0)
    return {'header_accessible_by_name': True, 'starts_collapsed': True,
            'pointer_expands_and_collapses': True, 'keyboard_does_not_toggle_stock_control': True,
            'computed_colors': colors, 'duration_option_is_visible': True, 'runner_stage_header_visible': True}


def stock_trace(page, stock, job, inventory=None):
    url = stock['base'] + '/' + stock['path'] + f"/-/jobs/{job['id']}"
    response = page.goto(url, wait_until='domcontentloaded')
    assert response.ok and response.headers.get('x-forge-web') == 'gitlab-ce'
    ui = inspect_log(page)
    status, headers, raw = browser_get(page, url + '/trace')
    assert status == 200 and headers.get('x-forge-web') == 'gitlab-ce'
    trace = json.loads(raw)
    if inventory:
        capture_inventory(inventory, 'stock_ce', page, url + '/raw', trace)
    return trace_contract(trace, job['id']) | {'browser': ui}


def paired(args, owner, root, env, stock, rust, browser):
    assert stock['path'] == rust['path'] and stock['sha'] == rust['sha']
    donor, pilot_sha = prepare_refs(root, *env, stock, rust, customize=formatted_configs)
    run_job(root / 'ce', env[0], stock['base'], owner['token'], stock['id'], 'main', stock['tag'],
            args.runner, {'donor-only'}, trace_marker=DONOR_MARKER, pipeline_source='api')
    wait_for(lambda: stock['call'](stock['scope'] + f"/pipelines/{donor['id']}")['status'] == 'success',
             'stock formatted pipeline did not reach success')
    donor_job, = stock['call'](stock['scope'] + f"/pipelines/{donor['id']}/jobs")
    binding = root / 'binding.json'
    save_binding(binding, {'forge_origin': rust['base'], 'project_path': stock['path'], 'username': owner['username'],
                           'ce_user_id': owner['user_id'], 'ce_project_id': stock['id'],
                           'forge_project_id': rust['id'], 'forge_token': rust['owner']['token'],
                           'submit': {'forge_user_id': rust['call']('/user')['id'], 'ref': BRANCH},
                           'result': {'ce_pipeline_id': donor['id'], 'ce_job_id': donor_job['id']}})
    with ce_browser.gateway(args.gateway, owner['base'], owner['base'], pipeline_inputs_binding=binding) as (port, _):
        context, page = signed_in(browser, port, owner)
        try:
            reference = stock_trace(page, stock, donor_job, args.inventory)
            pipe, pipeline_url = launch(page, owner, rust, pilot_sha)
            run_job(root / 'forge', env[1], rust['base'], rust['owner']['token'], rust['id'], BRANCH,
                    rust['tag'], args.runner, {'prepare', 'check'}, trace_marker=MARKER, pipeline_source='web')
            jobs = rust['call'](rust['scope'] + f"/pipelines/{pipe['id']}/jobs")
            row = next(job for job in jobs if job['name'] == 'check')
            assert row['status'] == 'success' and row['id'] != donor_job['id']
            url, replies = follow_job(page, pipeline_url, row)
            trace = replies[urlsplit(url).path + '/trace.json']
            assert trace.status == 200 and trace.headers.get('x-forge-web') == 'forge-job-trace'
            assert trace.headers.get('cache-control') == 'no-store'
            wire = trace.json()
            if args.inventory:
                capture_inventory(args.inventory, 'forge', page, url + '/raw', wire)
            actual = trace_contract(wire, row['id']) | {'browser': inspect_log(page)}
            assert actual == reference, (actual, reference)
        finally:
            context.close()
    return {'upstream': PIN, 'forge_commit': pilot_sha, 'official_runner_successful_jobs': {'forge': 2, 'ce': 1},
            'matched_ce_and_forge_log': reference}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'ce', 'upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--inventory', type=Path, help='Save sanitized section offsets and prefix types before comparison')
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert git(args.upstream, 'diff', 'HEAD', '--', *map(str, ORIGINAL)) == ''
    owner = json.loads(args.ce.read_text().splitlines()[-1])
    assert urlsplit(owner['base']).hostname == '127.0.0.1'
    label = 'job-format-' + uuid4().hex[:8]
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
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True) + '\n')
