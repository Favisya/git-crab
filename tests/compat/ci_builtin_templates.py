"""Compare embedded GitLab CE templates through CI Lint, Git push, and Runner."""
import argparse
import json
from pathlib import Path
import time
from urllib.parse import quote
from uuid import uuid4

from ci_rules import run_job
from run import api, disposable_server, smoke


def exercise(root, env, base, username, token, args):
    label = 'ci-template-' + uuid4().hex[:8]

    def call(path, method='GET', data=None, expected=200):
        status, body = api(base, token, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    project = (call('/projects/' + quote(args.project, safe='')) if args.project else
               call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                          'initialize_with_readme': True}, expected=201))
    assert project['visibility'] == 'private'
    scope = f"/projects/{project['id']}"
    ref_api = scope + '/repository/branches/' + label
    yaml = f'''include:
  - template: Bash.gitlab-ci.yml
default:
  tags: [{label}]
deploy1:
  rules:
    - when: never
'''
    work = root / 'client'
    smoke.git(env, 'init', '-b', 'main', work)
    (work / '.gitlab-ci.yml').write_text(yaml)
    smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
    smoke.git(env, '-c', 'user.name=Template QA', '-c', 'user.email=ci@example.invalid',
              'commit', '-m', 'Use built-in CE CI template', cwd=work)
    sha = smoke.git(env, 'rev-parse', 'HEAD', cwd=work).stdout.decode().strip()
    remote = base + '/' + project['path_with_namespace'] + '.git'
    smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + label, cwd=work,
              credentials=smoke.auth(username, token))
    try:
        for _ in range(120):
            found = call(scope + '/pipelines?ref=' + label)
            if found and found[0]['status'] == 'pending':
                pipeline, = found
                break
            time.sleep(.25)
        else:
            raise AssertionError(('pipeline did not become pending', found))
        lint_path = scope + '/ci/lint'
        lint = call(lint_path, 'POST', {'content': yaml, 'ref': label, 'dry_run': True, 'include_jobs': True})
        assert pipeline['sha'] == sha and lint['valid'], lint.get('errors')
        expected_jobs = {'build1', 'test1', 'test2'}
        assert {job['name'] for job in lint['jobs']} == expected_jobs, lint['jobs']
        template, = lint['includes']
        assert template == {'type': 'template', 'location': 'Bash.gitlab-ci.yml', 'blob': None,
                            'raw': 'https://gitlab.com/gitlab-org/gitlab/-/raw/master/lib/gitlab/ci/templates/Bash.gitlab-ci.yml',
                            'extra': {}, 'context_project': project['path_with_namespace'], 'context_sha': sha}, template

        nested = call(lint_path, 'POST', {'content': 'include: {template: Cosign.gitlab-ci.yml}\n', 'ref': label})
        assert [entry['location'] for entry in nested['includes']] == [
            'Cosign.gitlab-ci.yml', 'Docker.gitlab-ci.yml'], nested
        alias = call(lint_path, 'POST', {'content': 'include: {template: HTML.gitlab-ci.yml}\n', 'ref': label})
        assert [entry['location'] for entry in alias['includes']] == ['HTML.gitlab-ci.yml'], alias
        for missing in ('does-not-exist.gitlab-ci.yml', 'Bash.yml'):
            result = call(lint_path, 'POST', {'content': f'include: {{template: {missing}}}\n', 'ref': label})
            assert not result['valid'] and result['errors'], result
        assert run_job(root, env, base, token, project['id'], label, label, args.runner, expected_jobs,
                       trace_marker=b'Before script section')
        return {'matching_lint_metadata': True, 'recursively_resolved_builtin_templates': True,
                'category_alias_lookup': True, 'invalid_or_missing_template_rejected': True,
                'official_runner_completed_template_jobs': sorted(expected_jobs)}
    finally:
        call(ref_api, 'DELETE', expected=204)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--project', help='Disposable stock CE private project')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.base and not args.project:
        parser.error('provide a disposable private CE project')
    with disposable_server(args.base, prefix='forge-builtin-template-') as (root, env, base, username, token):
        result = exercise(root, env, base, username, token, args)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
    print('PASS: built-in templates, lint metadata, nested includes and official GitLab Runner')
