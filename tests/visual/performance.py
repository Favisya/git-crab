"""Measure matched desktop browser navigation on a live CE and a release Forge instance."""
import argparse
import json
import math
import os
import platform
import random
import re
import subprocess
from datetime import datetime, timezone
from pathlib import Path
from statistics import median

from playwright.sync_api import Error, TimeoutError, sync_playwright

from capture import VISIBLE_LOADERS, authenticate, relative
from fixture import ISSUE, api


# Script runs from document start (including after redirects). Record the first painted,
# font-ready frame with the fixture content and no visible skeleton. No screenshot I/O.
READY_SCRIPT = '''(function() {
    const spec = __SPEC__;
    const visible = (selector) => {
        const el = document.querySelector(selector);
        return el && el.checkVisibility() && el.getBoundingClientRect().height > 0;
    };
    const matches = () => spec.selectors.every(visible) && spec.words.every(word => document.body.innerText.includes(word))
        && (__LOADERS__)() === 0;
    const check = async () => {
        if (document.body && matches()) {
            await document.fonts.ready;
            await new Promise(requestAnimationFrame);
            await new Promise(requestAnimationFrame);
            if (matches()) {
                window.__uiParityReadyAt = performance.timeOrigin + performance.now();
                document.documentElement.dataset.uiParityReady = '1';
                return;
            }
        }
        setTimeout(check, 30);
    };
    document.addEventListener('DOMContentLoaded', check, {once:true});
})();'''.replace('__LOADERS__', VISIBLE_LOADERS)


def fresh(browser, cookies=None):
    return browser.new_context(viewport={'width': 1440, 'height': 900}, screen={'width': 1440, 'height': 900},
                               locale='en-US', timezone_id='UTC', reduced_motion='reduce', color_scheme='light',
                               device_scale_factor=1, storage_state={'cookies': cookies or [], 'origins': []})


def one(context, base, path, words, selectors, timeout):
    page = context.new_page()
    session = context.new_cdp_session(page)
    session.send('Network.enable')
    first_request = []

    def document_start(event):
        if event['type'] == 'Document' and event['request']['url'] == base + path and not first_request:
            first_request.append(event['wallTime'] * 1000)

    session.on('Network.requestWillBeSent', document_start)
    page.add_init_script(script=READY_SCRIPT.replace('__SPEC__', json.dumps({'words': words, 'selectors': selectors})))
    try:
        page.bring_to_front()
        response = page.goto(base + path, wait_until='commit', timeout=timeout)
        if response.status >= 400:
            return {'failure': 'http-error', 'status': response.status, 'url': relative(page.url)}
        page.locator('html[data-ui-parity-ready="1"]').wait_for(state='attached', timeout=timeout)
        values = page.evaluate('''() => {
            const n = performance.getEntriesByType('navigation')[0];
            const resources = performance.getEntriesByType('resource');
            return {ready: window.__uiParityReadyAt, ttfb_ms: n.responseStart, dcl_ms: n.domContentLoadedEventEnd,
                    resource_entries_at_read: resources.length, transfer_bytes_at_read:
                    resources.reduce((n,r) => n + r.transferSize, 0), nav_transfer_bytes:n.transferSize};
        }''')
        if not first_request:
            raise RuntimeError('missing initial navigation timestamp')
        duration = values.pop('ready') - first_request[0]
        if duration < 0:
            raise RuntimeError('inconsistent browser clock domains')
        return {'ready_ms': round(duration, 3), 'url': relative(page.url), **values}
    except TimeoutError:
        return {'failure': 'readiness-timeout', 'url': relative(page.url)}
    except Error as exc:
        if 'ERR_HTTP_RESPONSE_CODE_FAILURE' in str(exc):
            return {'failure': 'no-browser-document', 'url': relative(page.url)}
        raise
    finally:
        session.detach()
        page.close()


def summarize(samples):
    successes = [s for s in samples if 'ready_ms' in s]
    summary = {'attempted': len(samples), 'completed': len(successes), 'failed': len(samples) - len(successes)}
    for key in ['ready_ms', 'ttfb_ms', 'dcl_ms', 'transfer_bytes_at_read']:
        data = sorted(s[key] for s in successes)
        if data:
            summary[key] = {'p50': round(median(data), 3), 'p95': round(data[math.ceil(.95 * len(data)) - 1], 3)}
    return summary


def verify_candidate(args):
    if not args.forge_container:
        return None
    output = subprocess.check_output(['docker', 'exec', args.forge_container, 'sha256sum', '/proc/1/exe'], text=True)
    if output.split()[0] != args.forge_sha256:
        raise RuntimeError('the deployed Forge executable differs from the specified build')
    return args.forge_sha256


def save(path, report):
    temporary = path.with_name(path.name + '.part')
    temporary.write_text(json.dumps(report, indent=2) + '\n')
    temporary.replace(path)


def run(args):
    fixtures = json.loads(args.fixture.read_text())
    if fixtures['ce'] != fixtures['forge']:
        raise ValueError('fixture mismatch')
    fixture = fixtures['ce']
    prefix = '/' + fixture['path']
    paths = {
        'sign-in': ('/users/sign_in', [], ['[name="user[login]"]', '[name="user[password]"]', '[data-testid="sign-in-button"]']),
        'project': (prefix, ['README.md', 'src'], ['main']),
        'issue': (prefix + '/-/issues/' + str(fixture['issue']), [ISSUE, 'Add a setup example for local development.'], ['main']),
    }
    config = {side: json.loads(path.read_text()) for side, path in [('ce', args.ce), ('forge', args.forge)]}
    accounts = []
    for side, cfg in config.items():
        cfg['base'] = cfg['base'].rstrip('/')
        account = api(cfg, '/user')
        accounts.append((account['username'], account['name']))
        scope = '/projects/' + fixture['path'].replace('/', '%2F')
        if api(cfg, scope + '/repository/branches/main')['commit']['id'] != fixture['head']:
            raise RuntimeError('unexpected ' + side + ' fixture commit')
    if accounts[0] != accounts[1]:
        raise RuntimeError('benchmark accounts differ')
    ce_version = api(config['ce'], '/version')
    if ce_version['version'] != args.ce_revision or ce_version.get('enterprise') is not False:
        raise RuntimeError('the deployed GitLab version or edition differs from the requested CE')
    checked_executable = verify_candidate(args)
    workload = [(page, cache) for page in paths for cache in ('cold', 'warm')]
    results = []
    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=os.environ.get('CHROMIUM') or None)
        cookies = {}
        warm = {}
        for side, cfg in config.items():
            login = fresh(browser)
            authenticate(login, cfg)
            cookies[side] = login.cookies()
            login.close()
            for page, cache in workload:
                if cache == 'warm':
                    warm[side, page] = fresh(browser, cookies[side] if page != 'sign-in' else None)
        report = {'revisions': {'ce': args.ce_revision, 'forge': args.forge_revision}, 'chromium': browser.version,
                  'ce_version': {k: ce_version[k] for k in ('version', 'revision', 'enterprise')},
                  'forge_executable_sha256': checked_executable, 'fixture': fixture, 'environment': args.environment, 'started_at': datetime.now(timezone.utc).isoformat(),
                  'kernel': platform.release(), 'cpu_quota': Path('/sys/fs/cgroup/cpu.max').read_text().strip(),
                  'memory_limit': Path('/sys/fs/cgroup/memory.max').read_text().strip(), 'viewport': [1440, 900],
                  'rounds': args.rounds, 'samples_per_round': args.samples, 'warmups_per_target_workload': args.warmups,
                  'readiness_poll_ms': 30, 'timeout_ms': args.timeout, 'warmups': [], 'samples': results, 'round_environment': []}

        def sample(side, page, cache):
            ctx = warm[side, page] if cache == 'warm' else fresh(browser, cookies[side] if page != 'sign-in' else None)
            try:
                return one(ctx, config[side]['base'], *paths[page], args.timeout)
            finally:
                if cache == 'cold':
                    ctx.close()

        for page, cache in workload:
            for w in range(args.warmups):
                for side in ('ce', 'forge'):
                    report['warmups'].append({'page': page, 'cache': cache, 'side': side, **sample(side, page, cache)})
        for r in range(args.rounds):
            verify_candidate(args)
            order = workload.copy()
            random.Random(1962 + r).shuffle(order)
            report['round_environment'].append({'round': r + 1, 'utc': datetime.now(timezone.utc).isoformat(),
                                                'loadavg': os.getloadavg(), 'workload_order': order})
            for page, cache in order:
                for i in range(args.samples):
                    sides = ('ce', 'forge') if (r + i) % 2 == 0 else ('forge', 'ce')
                    for side in sides:
                        results.append({'round': r + 1, 'sample': i + 1, 'side': side, 'page': page, 'cache': cache,
                                        **sample(side, page, cache)})
                print('round', r + 1, page, cache, flush=True)
                save(args.output, report)
            verify_candidate(args)
        for ctx in warm.values():
            ctx.close()
        browser.close()
    report['completed_at'] = datetime.now(timezone.utc).isoformat()
    report['summary'] = [{ 'page': p, 'cache': c, 'side': s,
                           **summarize([v for v in results if (v['page'], v['cache'], v['side']) == (p, c, s)])}
                         for p, c in workload for s in ('ce', 'forge')]
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ['ce', 'forge', 'fixture', 'output']:
        parser.add_argument('--' + option, type=Path, required=True)
    parser.add_argument('--ce-revision', required=True)
    parser.add_argument('--forge-container', help='Verify the running PID 1 image in this Docker container each round')
    parser.add_argument('--forge-sha256', help='Expected lowercase SHA-256 for the deployed immutable executable')
    parser.add_argument('--forge-revision', required=True)
    parser.add_argument('--environment', required=True, help='Verified deployment, hardware, storage and load conditions')
    parser.add_argument('--rounds', type=int, default=3)
    parser.add_argument('--samples', type=int, default=10)
    parser.add_argument('--warmups', type=int, default=2)
    parser.add_argument('--timeout', type=int, default=30000)
    args = parser.parse_args()
    if bool(args.forge_container) != bool(args.forge_sha256) or (args.forge_sha256 and not re.fullmatch(r'[0-9a-f]{64}', args.forge_sha256)):
        parser.error('supply a container and full lowercase SHA-256 together')
    if min(args.samples, args.rounds, args.warmups, args.timeout) < 1 or args.output.exists():
        parser.error('use a new output file and positive counts')
    report = run(args)
    save(args.output, report)
    if any(r['failed'] for r in report['summary']) or any('failure' in r for r in report['warmups']):
        raise SystemExit(1)
