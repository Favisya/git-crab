"""Compare CI bridge failure reasons for a missing or empty target branch."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from urllib.parse import urlencode
from uuid import uuid4

from ci_deployments import wait_for
from run import PIN, api, git, disposable_server, smoke


def exercise(root, env, base, owner, token):
    label = 'trigger-missing-ref-' + uuid4().hex[:8]

    def call(path, method='GET', payload=None, expected=200):
        code, result = api(base, token, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    def push_yaml(work, project, ref, content):
        (work / '.gitlab-ci.yml').write_text(content)
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=CI QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Missing trigger ref fixture', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  f'HEAD:refs/heads/{ref}', cwd=work, credentials=smoke.auth(owner, token))
        return sha

    with ExitStack() as cleanup:
        def project(suffix):
            item = call('/projects', 'POST', {'name': label + '-' + suffix, 'visibility': 'private',
                        'initialize_with_readme': True, 'default_branch': 'main',
                        'auto_devops_enabled': False}, 201)
            path = f"/projects/{item['id']}"
            cleanup.callback(call, path, 'DELETE', expected=202)
            return item, path

        target, target_path = project('target')
        source, source_path = project('source')
        checkout = root / 'target'
        smoke.git(env, 'clone', '--branch', 'main', base + '/' + target['path_with_namespace'] + '.git',
                  checkout, credentials=smoke.auth(owner, token))
        target_sha = push_yaml(checkout, target, 'main', """
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "pipeline"'
unexpected:
  script: echo default branch was selected
""")
        wait_for(lambda: call(target_path + '/repository/branches/main')['commit']['id'] == target_sha,
                 'target default branch did not become visible')

        work = root / 'source'
        smoke.git(env, 'init', '-b', 'main', work)
        cases = {
            'absent_branch': label + '-absent',
            'absent_qualified_branch': 'refs/heads/' + label + '-absent',
            'empty_expanded_branch': '${UNSET_TRIGGER_BRANCH_' + label[-8:].upper() + '}',
        }
        results = {}
        for case, requested in cases.items():
            ref = case.replace('_', '-')
            sha = push_yaml(work, source, ref, f"""bridge:
  trigger:
    project: '{target['path_with_namespace']}'
    branch: '{requested}'
""")
            query = urlencode({'ref': ref, 'sha': sha, 'source': 'push'})
            pipeline, = wait_for(lambda: call(source_path + '/pipelines?' + query),
                                 f'{case}: source pipeline did not appear')
            path = source_path + f"/pipelines/{pipeline['id']}/bridges"

            def terminal_bridge():
                jobs = call(path)
                return next((job for job in jobs if job['status'] in ('failed', 'success')), None)

            job = wait_for(terminal_bridge, f'{case}: bridge did not settle')
            results[case] = {
                'status': job['status'],
                'failure_reason': job.get('failure_reason'),
                'has_downstream_pipeline': job['downstream_pipeline'] is not None,
            }
        return {'bridges': results, 'target_pipeline_count': len(call(target_path + '/pipelines?source=pipeline'))}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable CE with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-trigger-missing-ref-') as (root, env, base, owner, token):
        report = exercise(root, env, base, owner, token)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    expected = {'status': 'failed', 'failure_reason': 'downstream_pipeline_creation_failed',
                'has_downstream_pipeline': False}
    assert all(bridge == expected for bridge in report['bridges'].values()), report
    assert report['target_pipeline_count'] == 0, report
    print('PASS: absent and empty cross-project trigger refs')
