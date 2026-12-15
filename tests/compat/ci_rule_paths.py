"""Compare CI file conditions on GitLab CE and Forge using the same successive pushes."""
import argparse
import json
import os
from pathlib import Path
import tempfile
import time
import uuid
from urllib.parse import quote, urlencode

from run import api, server, smoke


def exercise(root, env, base, username, token, existing):
    label = 'ci-paths-' + uuid.uuid4().hex[:8]
    if existing:
        code, project = api(base, token, '/projects/' + quote(existing, safe=''))
        assert code == 200, code
    else:
        code, project = api(base, token, '/projects', 'POST', {
            'name': label, 'visibility': 'private', 'auto_devops_enabled': False,
        })
        assert code == 201, code
    target = f"/projects/{project['id']}"
    branch = label if existing else 'main'
    remote = base + '/' + project['path_with_namespace'] + '.git'
    work = root / 'repo'
    smoke.git(env, 'init', '-b', branch, work)
    config = f'''
default:
  tags: [{label}]
variables:
  CODE_ROOT: src
workflow:
  rules:
    - exists: [.gitlab-ci.yml]
ordinary:
  script: echo ordinary
docs:
  rules:
    - changes: ['docs/**/*.{{md,rst}}']
  script: echo docs
code:
  rules:
    - changes:
        paths: ['$CODE_ROOT/**/*.rs']
  script: echo code
directory:
  rules:
    - exists: ['$CODE_ROOT/']
  script: echo directory
path_and_source:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "push"'
      changes: ['src/**/*.rs']
      exists:
        paths: [src/.hidden.rs]
  script: echo all conditions passed
'''
    (work / '.gitlab-ci.yml').write_text(config)
    (work / 'docs').mkdir()
    (work / 'docs/notes.md').write_text('Initial content\n')
    (work / 'src').mkdir()

    def publish(message):
        smoke.git(env, 'add', '-A', cwd=work)
        smoke.git(env, '-c', 'user.name=CI QA', '-c', 'user.email=qa@example.test',
                  'commit', '-m', message, cwd=work)
        sha = smoke.git(env, 'rev-parse', 'HEAD', cwd=work).stdout.decode().strip()
        smoke.git(env, 'push', remote, f'HEAD:refs/heads/{branch}', cwd=work, credentials=smoke.auth(username, token))
        return sha

    def jobs(sha, source, expected):
        end = time.monotonic() + 30
        while time.monotonic() < end:
            query = urlencode({'ref': branch, 'sha': sha, 'source': source})
            code, rows = api(base, token, target + '/pipelines?' + query)
            assert code == 200, code
            if rows:
                pipeline, = rows
                code, entries = api(base, token, target + f"/pipelines/{pipeline['id']}/jobs")
                assert code == 200, code
                actual = sorted(item['name'] for item in entries)
                if actual == sorted(expected):
                    return actual
            time.sleep(.25)
        raise AssertionError(f'{source} with paths expected {expected}, got {actual if rows else rows}')

    initial = publish('Create branch with CI file conditions')
    report = {'new_branch': jobs(initial, 'push', ['ordinary', 'docs', 'code'])}
    (work / 'docs/notes.md').write_text('Updated documentation\n')
    docs = publish('Change only a Markdown file')
    report['docs_push'] = jobs(docs, 'push', ['ordinary', 'docs'])
    (work / 'src/.hidden.rs').write_text('fn sample() {}\n')
    code = publish('Add a source file under a dot path')
    report['code_push'] = jobs(code, 'push', ['ordinary', 'code', 'directory', 'path_and_source'])
    status, created = api(base, token, target + '/pipeline', 'POST', {'ref': branch})
    assert status == 201 and created['sha'] == code, status
    report['manual_without_diff'] = jobs(code, 'api', ['ordinary', 'docs', 'code', 'directory'])

    status, lint = api(base, token, target + '/ci/lint', 'POST', {
        'content': config, 'ref': branch, 'dry_run': True, 'include_jobs': True,
    })
    assert status == 200 and lint['valid'], (status, lint)
    report['lint'] = sorted(item['name'] for item in lint['jobs'])
    assert report['lint'] == ['code', 'directory', 'docs', 'ordinary', 'path_and_source']
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--project')
    parser.add_argument('--output', type=Path)
    arguments = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ci-rule-paths-') as directory:
        root, env = Path(directory), os.environ.copy()
        with server(root, env, arguments.base) as (base, username, token):
            report = exercise(root, env, base, username, token, arguments.project)
    if arguments.output:
        arguments.output.write_text(json.dumps(report, indent=2, sort_keys=True) + '\n')
    print('PASS: CI file existence, successive Git diffs, combined conditions, variables and lint')
