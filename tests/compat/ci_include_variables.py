"""Compare predefined variables in local and project includes with GitLab CE."""
import argparse
import json
from pathlib import Path
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

MARKER = b'include-variables-runner-verified'


def exercise(root, env, base, actor, token, runner):
    label = 'include-vars-' + uuid4().hex[:8]
    ref = label + '-topic'

    def call(path, method='GET', data=None, expected=200):
        status, body = api(base, token, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    project = call('/projects', 'POST', {
        'name': label, 'visibility': 'private', 'initialize_with_readme': True,
        'default_branch': 'main', 'auto_devops_enabled': False,
    }, 201)
    scope = f"/projects/{project['id']}"
    project_path = project['path_with_namespace']
    work = root / 'checkout'
    try:
        smoke.git(env, 'init', '-b', ref, work)
        config = f"""
default:
  tags: [{label}]
include:
  - '$CI_PROJECT_PATH/root.yml'
  - project: '${{CI_PROJECT_PATH}}'
    ref: '$CI_COMMIT_BRANCH'
    file:
      - 'ci/%CI_PROJECT_NAME%.yml'
      - 'ci/${{CI_PIPELINE_SOURCE}}.yml'
  - local: 'ci/$YAML_ONLY${{CI_DEFAULT_BRANCH}}.yml'
variables:
  YAML_ONLY: unavailable-before-config
"""
        (work / '.gitlab-ci.yml').write_text(config)
        jobs = {
            project_path + '/root.yml': 'root_job',
            f'ci/{label}.yml': 'project_job',
            'ci/push.yml': 'source_job',
            'ci/main.yml': 'default_branch_job',
            f'nested/{label}.yml': 'nested_job',
        }
        for path, job in jobs.items():
            file = work / path
            file.parent.mkdir(parents=True, exist_ok=True)
            content = f'{job}:\n  script: echo {MARKER.decode()}\n'
            if job == 'project_job':
                content = "include: {local: 'nested/${CI_PROJECT_NAME}.yml'}\n" + content
            file.write_text(content)
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=Includes QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Include with predefined variables', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + project_path + '.git', f'HEAD:refs/heads/{ref}',
                  credentials=smoke.auth(actor, token), cwd=work)

        def branch_ready():
            status, branch = api(base, token, scope + '/repository/branches/' + ref)
            return status == 200 and branch['commit']['id'] == sha

        wait_for(branch_ready, 'pushed CI include branch did not become visible')
        lint = call(scope + '/ci/lint', 'POST', {
            'content': config, 'ref': ref, 'dry_run': True, 'include_jobs': True,
        })
        assert lint['valid'], lint['errors']
        includes = {item['location'].lstrip('/'): item for item in lint['includes']}
        assert includes.keys() == jobs.keys(), list(includes)
        assert {job['name'] for job in lint['jobs']} == set(jobs.values()), lint['jobs']
        assert all(item['context_sha'] == sha for item in includes.values()), list(includes)
        for path in (f'ci/{label}.yml', 'ci/push.yml'):
            assert includes[path]['type'] == 'file', includes[path]
            assert includes[path]['extra'] == {'project': project_path, 'ref': ref}, includes[path]
        for path in (project_path + '/root.yml', 'ci/main.yml', f'nested/{label}.yml'):
            assert includes[path]['type'] == 'local', includes[path]

        assert run_job(root, env, base, token, project['id'], ref, label, runner,
                       set(jobs.values()), trace_marker=MARKER, pipeline_source='push')
        return {
            'lint_and_pipeline_expand_dollar_braced_and_percent_references': True,
            'project_ref_file_list_and_nested_local_expand': True,
            'yaml_job_variables_are_unavailable_during_include_resolution': True,
            'official_runner_executes_five_jobs_from_git_push': True,
        }
    finally:
        call(scope, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE server using QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', required=True, type=Path)
    parser.add_argument('--runner', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-include-vars-') as (root, env, base, actor, token):
        result = exercise(root, env, base, actor, token, args.runner.resolve())
    args.output.write_text(json.dumps(result, indent=2) + '\n')
    print('PASS: predefined variables in include paths and official Runner')
