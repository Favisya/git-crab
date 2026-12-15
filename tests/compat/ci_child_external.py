"""Compare static cross-project and built-in child includes with stock GitLab CE."""
import argparse
import json
from pathlib import Path
import time
from urllib.parse import quote, urlencode
from uuid import uuid4

from ci_rules import run_job
from run import api, disposable_server, smoke


def exercise(root, env, base, owner, token, args):
    label = 'ci-child-external-' + uuid4().hex[:8]
    refs = []

    def call(path, method='GET', data=None, expected=200, credential=token):
        status, body = api(base, credential, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    def project(suffix, existing):
        result = (call('/projects/' + quote(existing, safe='')) if existing else
                  call('/projects', 'POST', {'name': label + '-' + suffix, 'visibility': 'private',
                                             'initialize_with_readme': True}, 201))
        assert result['visibility'] == 'private'
        return result, f"/projects/{result['id']}"

    repository, scope = project('consumer', args.project)
    template, template_scope = project('library', args.template_project)
    if args.base:
        peer, peer_token = env['QA_PEER_USERNAME'], env['QA_PEER_TOKEN']
    else:
        peer = 'child-template-peer'
        peer_token = smoke.run(smoke.BINARY, 'create-user', peer, env=env).stdout.decode().strip()
    peer_id = call('/user', credential=peer_token)['id']
    membership = None

    def publish(work, destination, branch, actor=owner, credential=token):
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=Child Include QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Child CI template fixture', cwd=work)
        remote = base + '/' + destination['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + branch, cwd=work,
                  credentials=smoke.auth(actor, credential))
        if (destination['id'], branch) not in refs:
            refs.append((destination['id'], branch))
        return smoke.git(env, 'rev-parse', 'HEAD', cwd=work).stdout.decode().strip()

    def wait(check, situation):
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            if value := check():
                return value
            time.sleep(.25)
        raise AssertionError(situation)

    def bridge_for(branch, sha, terminal):
        query = urlencode({'ref': branch, 'sha': sha, 'source': 'push'})
        parent, = wait(lambda: call(scope + '/pipelines?' + query), 'parent pipeline did not start')
        path = scope + f"/pipelines/{parent['id']}"

        def settled():
            entries = call(path + '/bridges')
            if entries:
                bridge, = entries
                if bridge['status'] in ('failed', 'success'):
                    assert bridge['status'] == terminal, (terminal, bridge)
                    return bridge
            return None

        bridge = wait(settled, 'trigger did not settle')
        assert bridge['downstream_pipeline'], bridge
        child = bridge['downstream_pipeline']
        assert (child['ref'], child['sha'], child['source'], child['project_id']) == (
            branch, sha, 'parent_pipeline', repository['id'])
        return bridge, scope + f"/pipelines/{child['id']}"

    library = root / 'library'
    smoke.git(env, 'init', '-b', 'main', library)
    work = root / 'consumer'
    smoke.git(env, 'init', '-b', 'main', work)
    try:
        (library / 'jobs.yml').write_text('''
include:
  - local: /support.yml
variables:
  CHILD_MERGE_ORDER: project
verify:
  extends: .project-template
  script: exit 13
''')
        (library / 'support.yml').write_text('''
.project-template:
  stage: test
  variables:
    CHILD_INCLUDE_CONTEXT: library
''')
        library_ref = label + '-template'
        pinned = publish(library, template, library_ref)
        (library / 'support.yml').write_text('.project-template:\n  variables: {CHILD_INCLUDE_CONTEXT: new}\n')
        assert publish(library, template, library_ref) != pinned
        (work / '.gitlab-ci.yml').write_text(f'''
external-child:
  trigger:
    include:
      - project: {template['path_with_namespace']}
        ref: '{pinned}'
        file: /jobs.yml
      - template: Bash.gitlab-ci.yml
      - local: /local.yml
''')
        (work / 'support.yml').write_text('.project-template:\n  variables: {CHILD_INCLUDE_CONTEXT: consumer}\n')
        (work / 'local.yml').write_text(f'''
default:
  tags: [{label}]
variables:
  CHILD_MERGE_ORDER: local
deploy1:
  rules:
    - when: never
verify:
  script:
    - test "$CI_PIPELINE_SOURCE" = parent_pipeline
    - test "$CHILD_INCLUDE_CONTEXT" = library
    - test "$CHILD_MERGE_ORDER" = local
    - echo workflow-rule-variable-verified
''')
        source = label + '-allowed'
        sha = publish(work, repository, source)
        _, child = bridge_for(source, sha, 'success')
        expected = {'build1', 'test1', 'test2', 'verify'}
        assert {job['name'] for job in call(child + '/jobs')} == expected
        assert run_job(root, env, base, token, repository['id'], source, label, args.runner, expected,
                       trace_marker=b'Before script section', pipeline_source='parent_pipeline')
        assert call(child)['status'] == 'success'

        call(template_scope, expected=404, credential=peer_token)
        member_path = scope + f'/members/{peer_id}'
        call(member_path, expected=404)
        call(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 30}, 201)
        membership = member_path
        (work / 'README.md').write_text('Consumer-only developer fixture\n')
        restricted = label + '-denied'
        restricted_sha = publish(work, repository, restricted, peer, peer_token)
        failed, invalid = bridge_for(restricted, restricted_sha, 'failed')
        assert failed['failure_reason'] == 'downstream_pipeline_creation_failed', failed
        assert call(invalid)['status'] == 'failed'
        assert call(invalid + '/jobs') == []
        return {'pinned_project_include_after_branch_update': True,
                'nested_local_reads_project_library': True,
                'local_overlay_and_builtin_template_execute_together': True,
                'runner_completed_jobs': sorted(expected),
                'consumer_only_developer_cannot_load_private_library': True,
                'denied_child_persisted_with_no_jobs': True}
    finally:
        if membership:
            call(membership, 'DELETE', expected=204)
        for project_id, branch in reversed(refs):
            call(f'/projects/{project_id}/repository/branches/' + quote(branch, safe=''),
                 'DELETE', expected=204)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--project', help='Disposable private CE consumer')
    parser.add_argument('--template-project', help='Distinct disposable private CE library')
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.base and not (args.project and args.template_project and args.project != args.template_project):
        parser.error('provide two distinct private test projects for CE')
    with disposable_server(args.base, prefix='forge-child-external-') as (root, env, base, owner, token):
        report = exercise(root, env, base, owner, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: static external child includes, Git, permissions, and official GitLab Runner')
