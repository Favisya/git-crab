"""Compare a cross-project mirror bridge with GitLab CE and a real Runner."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from urllib.parse import urlencode
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

MARKER = b'cross-project-mirror-verified'


def exercise(args, root, env, base, username, token, cancel=None, target_terminal='success', with_after=True):
    label = 'cross-mirror-' + uuid4().hex[:8]
    source_tag = label + '-source'
    target_tag = label + '-target'

    def call(path, method='GET', payload=None, expected=200):
        code, response = api(base, token, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return response

    with ExitStack() as cleanup:
        def fixture(suffix, ref, config):
            project = call('/projects', 'POST', {
                'name': label + '-' + suffix,
                'visibility': 'private',
                'initialize_with_readme': True,
                'default_branch': 'main',
                'auto_devops_enabled': False,
            }, 201)
            path = f"/projects/{project['id']}"
            cleanup.callback(call, path, 'DELETE', expected=202)
            remote = base + '/' + project['path_with_namespace'] + '.git'
            work = root / suffix
            credentials = smoke.auth(username, token)
            smoke.git(env, 'clone', '--branch', 'main', remote, work, credentials=credentials)
            (work / '.gitlab-ci.yml').write_text(config)
            smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
            smoke.git(env, '-c', 'user.name=CI QA', '-c', 'user.email=ci@example.invalid',
                      'commit', '-m', 'Cross-project mirror fixture', cwd=work)
            sha = git(work, 'rev-parse', 'HEAD')
            smoke.git(env, 'push', remote, f'HEAD:refs/heads/{ref}', cwd=work,
                      credentials=credentials)
            return project, path, sha

        target, target_path, target_sha = fixture('target', 'main', f"""
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "pipeline"'
target:
  when: manual
  allow_failure: false
  tags: [{target_tag}]
  script:
    - test "$CI_PIPELINE_SOURCE" = pipeline
    - echo {MARKER.decode()}
    - exit {37 if target_terminal == 'failed' else 0}
""")
        wait_for(lambda: call(target_path + '/repository/branches/main')['commit']['id'] == target_sha,
                 'target revision did not appear')
        source_config = f"""
stages: [trigger, verify]
bridge:
  stage: trigger
  trigger:
    project: {target['path_with_namespace']}
    strategy: mirror
"""
        if with_after:
            source_config += f"""
after:
  stage: verify
  tags: [{source_tag}]
  script:
    - test "$CI_PIPELINE_SOURCE" = push
    - echo {MARKER.decode()}
"""
        source, source_path, source_sha = fixture('source', label, source_config)
        query = urlencode({'ref': label, 'sha': source_sha, 'source': 'push'})
        source_run, = wait_for(lambda: call(source_path + '/pipelines?' + query),
                               'source pipeline did not appear')
        source_run_path = source_path + f"/pipelines/{source_run['id']}"

        def bridge():
            bridges = call(source_run_path + '/bridges')
            if not bridges:
                return None
            job, = bridges
            return job

        linked = wait_for(lambda: (bridge() or {}).get('downstream_pipeline'),
                          'bridge did not link a target pipeline')
        assert (linked['project_id'], linked['ref'], linked['sha']) == (
            target['id'], 'main', target_sha), linked
        target_run_path = target_path + f"/pipelines/{linked['id']}"
        wait_for(lambda: call(target_run_path)['status'] == 'manual',
                 'target job did not enter its required manual state')
        wait_for(lambda: bridge()['status'] == 'manual',
                 'source bridge did not mirror the target manual state')
        wait_for(lambda: call(source_run_path)['status'] == 'manual',
                 'source pipeline did not enter the mirrored manual state')
        if with_after:
            after, = call(source_run_path + '/jobs')
            assert (after['name'], after['status']) == ('after', 'created'), after
        else:
            assert call(source_run_path + '/jobs') == []

        job, = call(target_run_path + '/jobs')
        assert (job['name'], job['status'], job['allow_failure']) == ('target', 'manual', False)

        def statuses():
            return {
                'source_pipeline': call(source_run_path)['status'],
                'bridge': bridge()['status'],
                'source_after': call(source_run_path + '/jobs')[0]['status'] if with_after else None,
                'target_pipeline': call(target_run_path)['status'],
                'target_job': call(target_run_path + '/jobs')[0]['status'],
            }

        if cancel == 'target':
            call(target_run_path + '/cancel', 'POST')
            wait_for(lambda: bridge()['status'] == 'canceled' and call(source_run_path)['status'] == 'canceled',
                     'target cancellation did not reach the source pipeline')
            snapshot = statuses()
            assert snapshot['target_pipeline'] == snapshot['target_job'] == 'canceled', snapshot
            assert snapshot['source_after'] == 'skipped', snapshot
            return snapshot

        if cancel == 'source':
            call(source_run_path + '/cancel', 'POST')
            wait_for(lambda: bridge()['status'] == 'canceled' and call(source_run_path)['status'] == 'canceled',
                     'source cancellation did not settle')
            snapshot = statuses()
            assert snapshot['target_pipeline'] == snapshot['target_job'] == 'manual', snapshot
            assert snapshot['source_after'] == ('canceled' if with_after else None), snapshot
            if target_terminal == 'canceled':
                call(target_run_path + '/cancel', 'POST')
            else:
                call(target_path + f"/jobs/{job['id']}/play", 'POST')
                assert run_job(root, env, base, token, target['id'], 'main', target_tag, args.runner,
                               {'target'}, trace_marker=MARKER, pipeline_source='pipeline',
                               expected_status=target_terminal)
            wait_for(lambda: call(target_run_path)['status'] == target_terminal,
                     'target did not finish after the source was canceled')
            wait_for(lambda: bridge()['status'] == target_terminal,
                     'source bridge did not mirror the terminal target status after cancellation')
            source_status = 'canceled' if with_after and target_terminal == 'success' else target_terminal
            wait_for(lambda: call(source_run_path)['status'] == source_status,
                     f'source pipeline did not settle at {source_status}')
            final = statuses()
            assert final['target_job'] == target_terminal, final
            assert final['bridge'] == target_terminal, final
            assert final['source_after'] == snapshot['source_after'], final
            return {'after_cancel': snapshot, 'after_target_completion': final}

        call(target_path + f"/jobs/{job['id']}/play", 'POST')
        assert run_job(root, env, base, token, target['id'], 'main', target_tag, args.runner,
                       {'target'}, trace_marker=MARKER, pipeline_source='pipeline')
        wait_for(lambda: bridge()['status'] == 'success', 'source bridge did not mirror target success')
        assert call(target_run_path)['status'] == 'success'
        wait_for(lambda: call(source_run_path + '/jobs')[0]['status'] == 'pending',
                 'source verification stage did not become runnable')
        assert run_job(root, env, base, token, source['id'], label, source_tag, args.runner,
                       {'after'}, trace_marker=MARKER, pipeline_source='push')
        wait_for(lambda: call(source_run_path)['status'] == 'success',
                 'source pipeline did not become successful')
    return {
        'bridge_links_other_project_at_its_current_default_branch_sha': True,
        'required_manual_target_is_mirrored_and_blocks_the_source_stage': True,
        'official_runner_success_in_the_target_releases_the_source_stage': True,
        'official_runner_completes_the_source_pipeline': True,
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable CE with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--cancel', action='store_true', help='Check cancellation in both directions')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-cross-project-mirror-') as (root, env, base, username, token):
        if args.cancel:
            report = {}
            cases = (
                ('target', 'target', 'canceled', True),
                ('source_then_success', 'source', 'success', True),
                ('source_then_failed', 'source', 'failed', True),
                ('source_then_canceled', 'source', 'canceled', True),
                ('source_bridge_only_then_success', 'source', 'success', False),
                ('source_bridge_only_then_failed', 'source', 'failed', False),
            )
            for name, direction, terminal, with_after in cases:
                fixture_root = root / name
                fixture_root.mkdir()
                report[name] = exercise(args, fixture_root, env, base, username, token,
                                        direction, terminal, with_after)
        else:
            report = exercise(args, root, env, base, username, token)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    if args.cancel:
        print('PASS: cross-project mirror cancellation in both directions')
    else:
        print('PASS: cross-project mirror waits for the target and releases the source stage')
