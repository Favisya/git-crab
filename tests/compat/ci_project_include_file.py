"""Compare CI Lint diagnostics for absent and blank project and nested local includes."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from urllib.parse import urlsplit
from uuid import uuid4

from run import PIN, api, git, disposable_server, smoke

EXPECTED = {
    'missing': ['Project `<template>` file `absent.yml` does not exist!'],
    'empty': ['Project `<template>` file `empty.yml` is empty!'],
    'whitespace': ['Project `<template>` file `whitespace.yaml` is empty!'],
    'nested_local': ['Local file `absent.yml` does not exist!'],
    'nested_local_empty': ['Local file `empty.yml` is empty!'],
    'nested_local_whitespace': ['Local file `whitespace.yaml` is empty!'],
    'rules_exclude_missing': True,
    'valid_file_included': True,
    'lint_created_no_pipelines': True,
}


def exercise(root, args, env, base, owner, token):
    suffix = uuid4().hex[:8]

    def call(path, method='GET', payload=None, expected=200):
        status, body = api(base, token, path, method, payload)
        assert status == expected, (method, path, status, expected)
        return body

    with ExitStack() as cleanup:
        def project(role):
            entry = call('/projects', 'POST', {'name': f'include-file-{role}-{suffix}',
                         'visibility': 'private', 'initialize_with_readme': True,
                         'auto_devops_enabled': False}, 201)
            path = f"/projects/{entry['id']}"
            if args.base:
                cleanup.callback(call, path, 'DELETE', expected=202)
            return entry, path

        template, _ = project('template')
        _, consumer_path = project('consumer')
        template_name = template['path_with_namespace']
        work = root / 'files'
        smoke.git(env, 'init', '-b', 'templates', work)
        (work / 'empty.yml').touch()
        (work / 'whitespace.yaml').write_text('  \n\t\n')
        (work / 'nested.yml').write_text('include: /absent.yml\n')
        (work / 'nested-empty.yml').write_text('include: /empty.yml\n')
        (work / 'nested-whitespace.yml').write_text('include: /whitespace.yaml\n')
        (work / 'valid.yml').write_text('external_job:\n  script: echo external\n')
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=CI QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Add cross-project lint file fixtures', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        remote = base + '/' + template_name + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/templates', cwd=work,
                  credentials=smoke.auth(owner, token))

        def lint(file, **extra):
            content = json.dumps({
                'include': [{'project': template_name, 'ref': sha, 'file': '/' + file, **extra}],
                'root_job': {'script': 'echo root'},
            })
            return call(consumer_path + '/ci/lint', 'POST', {'content': content, 'include_jobs': True})

        actual = {}
        for case, file in [('missing', 'absent.yml'), ('empty', 'empty.yml'),
                           ('whitespace', 'whitespace.yaml'), ('nested_local', 'nested.yml'),
                           ('nested_local_empty', 'nested-empty.yml'),
                           ('nested_local_whitespace', 'nested-whitespace.yml')]:
            result = lint(file)
            assert result['valid'] == (not result['errors']), case
            actual[case] = [error.replace(template_name, '<template>') for error in result['errors']]
            if not result['valid']:
                assert result['jobs'] == [] and result['includes'] is None, case

        skipped = lint('absent.yml', rules=[{'when': 'never'}])
        actual['rules_exclude_missing'] = (skipped['valid'] and not skipped['includes']
                                          and [job['name'] for job in skipped['jobs']] == ['root_job'])
        valid = lint('valid.yml')
        actual['valid_file_included'] = (valid['valid'] and
                                         [file['type'] for file in valid['includes']] == ['file'] and
                                         {job['name'] for job in valid['jobs']} == {'external_job', 'root_job'})
        actual['lint_created_no_pipelines'] = call(consumer_path + '/pipelines') == []
        return actual


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable local CE with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.base and urlsplit(args.base).hostname != '127.0.0.1':
        parser.error('stock CE must be a local test instance')
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-project-include-file-') as (root, env, base, owner, token):
        actual = exercise(root, args, env, base, owner, token)
    args.output.write_text(json.dumps(actual, indent=2) + '\n')
    assert actual == EXPECTED, actual
    print('PASS: missing and blank project includes return stock CE diagnostics')
