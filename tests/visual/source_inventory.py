"""Inventory CE's versioned Webpack page entrypoints and optionally map observed scripts."""
import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path, PurePosixPath
import subprocess


PREFIX = 'app/assets/javascripts/pages/'


def read_git(checkout, *args):
    return subprocess.check_output(['git', '-C', checkout, *args], text=True).strip()


def browser_contracts(report):
    pages = defaultdict(lambda: {'assets': set(), 'requests': set(), 'graphql': set(), 'views': {}})
    for row in report['results']:
        trace = row.get('contract')
        if trace is None:
            continue
        page = pages[row['page']]
        page['views'][row['viewport']] = {
            'status': row['status'], 'result': row['result'], 'html_page': row.get('page_id'),
            'document': trace['document'], 'bootstrap': trace['bootstrap'],
            'external_origins': trace['external_origins'],
        }
        page['assets'].update(map(tuple, trace['assets']))
        for verb, path, status, resource, operations in trace['requests']:
            page['requests'].add((verb, path, status, resource))
            page['graphql'].update((kind, name, status) for kind, name in operations)
    for page in pages.values():
        for key in ('assets', 'requests', 'graphql'):
            page[key] = sorted(page[key])
    return dict(pages)


def inventory(checkout, revision, captures, forge_captures=()):
    sha = read_git(checkout, 'rev-parse', revision + '^{commit}')
    version = read_git(checkout, 'show', sha + ':VERSION')
    paths = read_git(checkout, 'ls-tree', '-r', '--name-only', sha, '--', PREFIX).splitlines()
    entries = sorted('pages.' + '.'.join(PurePosixPath(p.removeprefix(PREFIX)).parent.parts) for p in paths if p.endswith('/index.js'))
    seen = defaultdict(set)
    pages = set()
    contracts = []
    for capture in captures:
        report = json.loads(capture.read_text())
        if report['side'] != 'ce' or report['revision'] not in (version, 'v' + version, sha):
            raise ValueError('capture is not from the specified CE release')
        observed = browser_contracts(report)
        if observed:
            contracts.append({'side': 'ce', 'revision': sha, 'chromium': report['chromium'], 'pages': observed})
        for row in report['results']:
            if row['result'] != 'observed':
                continue
            if 'page_scripts' not in row:
                raise ValueError('capture predates script-inventory instrumentation')
            if row.get('page_id'):
                pages.add(row['page_id'])
            for script in row['page_scripts']:
                name = script.removesuffix('.vue3')
                if name not in entries:
                    raise ValueError('observed script absent from release: ' + name)
                seen[name].add(row['page'])
    namespace = lambda entry: entry.split('.')[1]
    groups = Counter(map(namespace, entries))
    result = {'ce_revision': sha, 'version': version, 'source_glob': PREFIX + '**/index.js',
              'source_page_entries': len(entries), 'by_namespace': dict(sorted(groups.items())), 'entries': entries}
    if captures:
        result.update(observed_ce_page_ids=sorted(pages), observed_ce_script_count=len(seen),
                      observed_ce_scripts={name: sorted(scenes) for name, scenes in sorted(seen.items())})
    for capture in forge_captures:
        report = json.loads(capture.read_text())
        if report['side'] != 'forge' or not report.get('executable_sha256'):
            raise ValueError('Forge capture needs the verified executable hash')
        observed = browser_contracts(report)
        if not observed:
            raise ValueError('Forge capture has no HTTP contracts')
        contracts.append({'side': 'forge', 'revision': report['revision'], 'chromium': report['chromium'],
                          'executable_sha256': report['executable_sha256'], 'pages': observed})
    if contracts:
        result['browser_contracts'] = contracts
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--checkout', type=Path, required=True)
    parser.add_argument('--revision', required=True)
    parser.add_argument('--capture', type=Path, action='append', default=[])
    parser.add_argument('--forge-capture', type=Path, action='append', default=[])
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    result = inventory(args.checkout, args.revision, args.capture, args.forge_capture)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
