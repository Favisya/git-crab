"""Exercise immutable cross-project CI templates with both a Runner and GitLab permissions."""
import argparse
import json
from pathlib import Path
import time
from urllib.parse import quote, urlencode
from uuid import uuid4

from ci_rules import run_job
from run import api, disposable_server, smoke


def exercise(root, env, base, owner, token, args):
    prefix = 'ci-project-include-' + uuid4().hex[:8]
    refs = []

    def call(path, method='GET', data=None, expected=200, auth=token):
        status, body = api(base, auth, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    def project(label, existing):
        if existing:
            entry = call('/projects/' + quote(existing, safe=''))
        else:
            entry = call('/projects', 'POST', {
                'name': prefix + '-' + label, 'visibility': 'private', 'initialize_with_readme': True,
            }, expected=201)
        assert entry['visibility'] == 'private'
        return '/projects/' + str(entry['id']), entry

    def checkout(path):
        path.mkdir()
        smoke.git(env, 'init', '-b', 'main', path)
        return path

    def publish(path, entry, ref, actor=owner, credential=token):
        smoke.git(env, 'add', '.', cwd=path)
        smoke.git(env, '-c', 'user.name=Template QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Cross-project CI fixture', cwd=path)
        remote = base + '/' + entry['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/' + ref, credentials=smoke.auth(actor, credential), cwd=path)
        return smoke.git(env, 'rev-parse', 'HEAD', cwd=path).stdout.decode().strip()

    def wait_for(ref, sha, status=None):
        url = consumer_path + '/pipelines?' + urlencode({'ref': ref, 'sha': sha, 'source': 'push'})
        deadline = time.monotonic() + 35
        while time.monotonic() < deadline:
            pipelines = call(url)
            if pipelines and (status is None or pipelines[0]['status'] == status):
                assert len(pipelines) == 1
                return pipelines[0]
            time.sleep(.25)
        raise AssertionError(('missing pipeline', ref, status, pipelines))

    template_path, template = project('template', args.template_project)
    consumer_path, consumer = project('consumer', args.project)
    if args.base:
        peer, peer_token = env['QA_PEER_USERNAME'], env['QA_PEER_TOKEN']
    else:
        peer = 'template-peer'
        peer_token = smoke.run(smoke.BINARY, 'create-user', peer, env=env).stdout.decode().strip()
    peer_id = call('/user', auth=peer_token)['id']
    membership = None

    try:
        fixture = checkout(root / 'template')
        (fixture / 'jobs.yml').write_text(
            'include:\n  - local: /support.yml\n'
            'from_template:\n  extends: .support\n  script: echo workflow-rule-variable-verified\n')
        (fixture / 'support.yml').write_text(f'.support:\n  tags: [{prefix}]\n')
        template_ref = prefix + '-template'
        refs.append((template_path, template_ref))
        pinned = publish(fixture, template, template_ref)
        (fixture / 'jobs.yml').write_text('different:\n  script: echo wrong revision\n')
        assert publish(fixture, template, template_ref) != pinned

        config = ('include:\n'
                  f'  - project: {template["path_with_namespace"]}\n'
                  f'    ref: {pinned}\n'
                  '    file: [/jobs.yml]\n')
        consumer_ref = prefix + '-allowed'
        work = checkout(root / 'consumer')
        (work / '.gitlab-ci.yml').write_text(config)
        refs.append((consumer_path, consumer_ref))
        sha = publish(work, consumer, consumer_ref)
        pipeline = wait_for(consumer_ref, sha, status='pending')
        jobs = call(consumer_path + f"/pipelines/{pipeline['id']}/jobs")
        assert {job['name'] for job in jobs} == {'from_template'}, jobs
        lint = call(consumer_path + '/ci/lint', 'POST', {
            'content': config, 'ref': consumer_ref, 'dry_run': True, 'include_jobs': True,
        })
        assert lint['valid'], lint['errors']
        assert {job['name'] for job in lint['jobs']} == {'from_template'}
        entries = {entry['type']: entry for entry in lint['includes']}
        assert set(entries) == {'file', 'local'}, lint['includes']
        assert entries['file']['context_project'] == consumer['path_with_namespace'], entries
        assert entries['file']['context_sha'] == sha, entries
        assert entries['file']['extra'] == {'project': template['path_with_namespace'], 'ref': pinned}, entries
        assert entries['local']['context_sha'] == pinned, entries
        assert entries['local']['context_project'] == template['path_with_namespace'], entries
        assert all('/-/' in entry['blob'] and pinned in entry['blob'] for entry in entries.values()), entries
        assert run_job(root, env, base, token, consumer['id'], consumer_ref, prefix, args.runner, {'from_template'})

        call(template_path, expected=404, auth=peer_token)
        member_path = consumer_path + f'/members/{peer_id}'
        call(member_path, expected=404)
        call(consumer_path + '/members', 'POST', {'user_id': peer_id, 'access_level': 30}, expected=201)
        membership = member_path
        denied = call(consumer_path + '/ci/lint', 'POST', {'content': config}, auth=peer_token)
        assert not denied['valid'] and denied['errors'], denied
        (work / 'README.md').write_text('Make a new push as the consumer-only developer\n')
        no_access = prefix + '-denied'
        refs.append((consumer_path, no_access))
        peer_sha = publish(work, consumer, no_access, peer, peer_token)
        rejected = wait_for(no_access, peer_sha, status='failed')
        jobs = call(consumer_path + f"/pipelines/{rejected['id']}/jobs")
        assert jobs == [], jobs
        return {'pinned_after_ref_change': True, 'nested_local_uses_template_repository': True,
                'lint_reports_source': True, 'official_runner_executed_template_job': True,
                'unauthorized_lint_rejected': True, 'unauthorized_push_has_no_jobs': True,
                'include_types': sorted(entry['type'] for entry in lint['includes'])}
    finally:
        if membership:
            call(membership, 'DELETE', expected=204)
        for path, ref in reversed(refs):
            status, _ = api(base, token, path + '/repository/branches/' + quote(ref, safe=''), 'DELETE')
            assert status in (204, 404), status


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--project', help='Existing private consumer on the disposable CE')
    parser.add_argument('--template-project', help='Existing private template project on the disposable CE')
    parser.add_argument('--runner', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    if args.base and not (args.project and args.template_project and args.project != args.template_project):
        parser.error('set two distinct private test projects for the CE comparison')
    with disposable_server(args.base, prefix='ci-template-') as (root, env, base, owner, token):
        result = exercise(root, env, base, owner, token, args)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
    print('PASS: private project templates, pinned refs, nested includes, official Runner and actor checks')
