"""Compare the empty and populated pipeline index against a local GitLab CE."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import uuid

from playwright.sync_api import sync_playwright

from capture import SIZES, authenticate, capture_page, context
from fixture import api, git
from performance import one, summarize


def commit(root, name):
    identity = {'GIT_AUTHOR_NAME': 'UI Parity', 'GIT_AUTHOR_EMAIL': 'ui@example.test',
                'GIT_COMMITTER_NAME': 'UI Parity', 'GIT_COMMITTER_EMAIL': 'ui@example.test',
                'GIT_AUTHOR_DATE': '2026-01-14T12:00:00Z', 'GIT_COMMITTER_DATE': '2026-01-14T12:00:00Z'}
    git(root, 'add', '.')
    git(root, 'commit', '-m', name, env=identity)
    return git(root, 'rev-parse', 'HEAD')


def push(root, cfg, path):
    credentials = base64.b64encode((cfg['username'] + ':' + cfg['token']).encode()).decode()
    git(root, 'push', cfg['base'] + path + '.git', 'HEAD:refs/heads/main', env={
        'GIT_CONFIG_COUNT': '1', 'GIT_CONFIG_KEY_0': 'http.extraHeader',
        'GIT_CONFIG_VALUE_0': 'Authorization: Basic ' + credentials, 'GIT_TERMINAL_PROMPT': '0',
    })


def wait_for_pipeline(cfg, project, sha):
    end = time.monotonic() + 60
    while time.monotonic() < end:
        pipelines = api(cfg, f"/projects/{project['id']}/pipelines")
        if len(pipelines) == 1 and pipelines[0].get('sha') == sha and pipelines[0].get('status') == 'pending':
            return
        time.sleep(.3)
    raise RuntimeError('expected a single pending push pipeline on the fixture SHA')


def compare(args, root, configs):
    project_name = 'pipeline-parity-' + uuid.uuid4().hex[:8]
    git(root, 'init', '--initial-branch=main')
    (root / 'README.md').write_text('# Pipeline index comparison\n')
    commit(root, 'Create comparison project')
    projects = {side: api(cfg, '/projects', 'POST', {
        'name': project_name, 'path': project_name, 'visibility': 'private',
        'default_branch': 'main', 'auto_devops_enabled': False,
    }) for side, cfg in configs.items()}
    paths = {project['path_with_namespace'] for project in projects.values()}
    if len(paths) != 1:
        raise RuntimeError('expected matching project namespaces')
    path = '/' + paths.pop()
    for cfg in configs.values():
        push(root, cfg, path)
    endpoint = path + '/-/pipelines'
    configure_title = 'Compile the parity fixture'
    gitlab = api(configs['ce'], '/version')
    if gitlab['version'] != '19.6.2' or gitlab['enterprise']:
        raise RuntimeError('expected stock GitLab CE 19.6.2')

    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=os.environ.get('CHROMIUM'))
        browsers = {side: {size: context(browser, size) for size in SIZES} for side in configs}
        for side, contexts in browsers.items():
            for ctx in contexts.values():
                authenticate(ctx, configs[side])
        captures = {side: [] for side in configs}

        def capture(name, words):
            for side, contexts in browsers.items():
                for size, ctx in contexts.items():
                    brand = 'GitLab' if side == 'ce' else 'GitCrab'
                    expected = [word.format(brand=brand) for word in words]
                    result = capture_page(ctx, configs[side]['base'], (name, endpoint, expected, 'main'),
                                          args.output / side, size, False)
                    captures[side].append(result)

        capture('pipelines-onboarding', ['Get started with {brand} CI/CD', 'Try test template'])
        (root / '.gitlab-ci.yml').write_text(
            f'build:\n  stage: build\n  tags: [{project_name}]\n  script: echo hello\n'
        )
        sha = commit(root, configure_title)
        for side, cfg in configs.items():
            push(root, cfg, path)
            wait_for_pipeline(cfg, projects[side], sha)
        capture('pipelines-populated', [configure_title, 'Pending'])

        timings = {side: [] for side in configs}
        for iteration in range(args.samples + 1):
            order = ['ce', 'forge'] if iteration % 2 == 0 else ['forge', 'ce']
            for side in order:
                sample = one(browsers[side]['desktop'], configs[side]['base'], endpoint,
                             [configure_title, 'Pending'], ['[data-testid="pipeline-table-row"]'], 15000)
                if iteration:
                    timings[side].append(sample)
        for side in configs:
            data = {'side': side, 'revision': gitlab['revision'] if side == 'ce' else args.revision,
                    'account': configs[side]['username'],
                    'fixture': {'path': path, 'head': sha}, 'settings': {'viewport': SIZES},
                    'chromium': browser.version, 'results': captures[side]}
            (args.output / side / 'capture.json').write_text(json.dumps(data, indent=2, ensure_ascii=False) + '\n')
            for ctx in browsers[side].values():
                ctx.close()
        browser.close()
    with args.binary.open('rb') as binary:
        sha256 = hashlib.file_digest(binary, 'sha256').hexdigest()
    results = {side: summarize(samples) for side, samples in timings.items()}
    (args.output / 'timings.json').write_text(json.dumps({
        'fixture': {'path': path, 'head': sha}, 'forge_revision': args.revision, 'forge_binary_sha256': sha256,
        'samples': timings, 'summary': results,
    }, indent=2) + '\n')
    print(json.dumps(results, indent=2))
    return int(any(row['result'] != 'observed' for rows in captures.values() for row in rows)
               or any(row['failed'] for row in results.values()))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ce', required=True, type=Path)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--revision', required=True)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--samples', type=int, default=10)
    args = parser.parse_args()
    if args.samples < 1:
        parser.error('at least one measured navigation per server is required')
    for side in ('ce', 'forge'):
        (args.output / side).mkdir(parents=True, exist_ok=True)
    os.environ['FORGE_BIN'] = str(args.binary.resolve(strict=True))
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    import smoke

    ce = json.loads(args.ce.read_text())
    with tempfile.TemporaryDirectory(prefix='pipeline-visual-') as directory:
        root, env = Path(directory), os.environ.copy()
        with smoke.cluster(root, env) as dsn:
            env['DATABASE_URL'] = dsn
            token = smoke.run(smoke.BINARY, 'create-user', ce['username'], env=env).stdout.decode().strip()
            subprocess.run([smoke.BINARY, 'set-password', ce['username']], env=env,
                           input=ce['password'] + '\n', text=True, check=True, stdout=subprocess.DEVNULL)
            with smoke.application(root, env) as base:
                local = {**ce, 'base': base, 'token': token}
                source = root / 'fixture'
                source.mkdir()
                status = compare(args, source, {'ce': ce, 'forge': local})
    sys.exit(status)
