"""Exercise the stock CI graph across nested downstream pipelines and membership changes."""

import argparse
import json
import os
from pathlib import Path
from uuid import uuid4

from ci_deployments import wait_for
from ci_pipeline_details_graphql import graphql
from run import PIN, api, disposable_server, git, smoke

DOCUMENT = Path('app/graphql/queries/pipelines/get_pipeline_details.query.graphql')


def exercise(root, env, base, actor, token, reporter, document, *, ce=False):
    label = 'ci-downstream-' + uuid4().hex[:8]
    projects = []

    def call(path, method='GET', payload=None, expected=200):
        code, result = api(base, token, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    def setup(suffix, config, child=None):
        name = f'{label}-{suffix}'
        project = call('/projects', 'POST', {
            'name': name, 'visibility': 'private', 'auto_devops_enabled': False,
            'default_branch': 'main',
        }, 201)
        path = f"/projects/{project['id']}"
        projects.append(path)
        work = root / suffix
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(config)
        if child:
            (work / 'child.yml').write_text(child)
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=CI QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Downstream graph fixture', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  'HEAD:refs/heads/main', cwd=work, credentials=smoke.auth(actor, token))
        wait_for(lambda: api(base, token, path + '/repository/branches/main')[0] == 200,
                 'branch was not visible')
        return project, path, sha

    def ref(pipeline):
        return f"gid://gitlab/Ci::Pipeline/{pipeline['id']}"

    def stage_jobs(graph):
        return {job['name']: job for stage in graph['stages']['nodes']
                for group in stage['groups']['nodes'] for job in group['jobs']['nodes']}

    def link(pipeline, kind):
        base = f"{project_paths[kind]}/-/pipelines/{pipeline['id']}"
        return '/' + base

    def graph(project, pipeline, credential=token):
        graph_document = document.replace('      iid\n      usesNeeds',
                                          '      iid\n      sourceJob { id name }\n      usesNeeds')
        detail = graphql(base, credential, graph_document, project['path_with_namespace'], pipeline['iid'])
        return detail and detail['pipeline']

    try:
        target, target_scope, target_sha = setup('target', '''\
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "pipeline"'
nested:
  trigger:
    include: child.yml
    strategy: mirror
''', 'approve: {when: manual, allow_failure: false, script: echo reviewed}\n')
        source, source_scope, source_sha = setup('source', f'''\
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
child-bridge:
  trigger:
    project: {target['path_with_namespace']}
    strategy: mirror
''')
        project_paths = {'source': source['path_with_namespace'], 'target': target['path_with_namespace']}
        parent = call(source_scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
        assert parent['sha'] == source_sha

        def find_downstream(scope, pipeline):
            bridge, = call(f"{scope}/pipelines/{pipeline['id']}/trigger_jobs")
            return bridge.get('downstream_pipeline')

        middle = wait_for(lambda: find_downstream(source_scope, parent), 'project bridge did not link')
        nested = wait_for(lambda: find_downstream(target_scope, middle), 'child bridge did not link')
        assert middle['sha'] == nested['sha'] == target_sha
        wait_for(lambda: all(call(f"{scope}/pipelines/{pipe['id']}")['status'] == 'manual'
                             for scope, pipe in [(source_scope, parent), (target_scope, middle),
                                                 (target_scope, nested)]), 'manual state did not propagate')

        code, reporter_user = api(base, reporter, '/user')
        assert code == 200
        member = {'user_id': reporter_user['id'], 'access_level': 20}
        call(source_scope + '/members', 'POST', member, 201)
        inaccessible = graph(source, parent, reporter)
        assert graph(target, middle, reporter) is None
        assert inaccessible['downstream']['nodes'] == [], inaccessible
        assert stage_jobs(inaccessible)['child-bridge']['status']['detailsPath'] is None
        call(target_scope + '/members', 'POST', member, 201)

        reports = {}
        for credential, role in [(token, 'owner'), (reporter, 'reporter')]:
            original = graph(source, parent, credential)
            child = graph(target, middle, credential)
            last = graph(target, nested, credential)
            assert original['upstream'] is None
            direct, = original['downstream']['nodes']
            indirect, = child['downstream']['nodes']
            assert direct['sourceJob']['name'] == 'child-bridge'
            assert indirect['sourceJob']['name'] == 'nested'
            assert child['sourceJob']['name'] == 'child-bridge'
            assert last['sourceJob']['name'] == 'nested'
            assert (direct['id'], indirect['id'], child['upstream']['id'], last['upstream']['id']) == (
                ref(middle), ref(nested), ref(parent), ref(middle))
            assert (direct['path'], indirect['path'], child['upstream']['path'], last['upstream']['path']) == (
                link(middle, 'target'), link(nested, 'target'), link(parent, 'source'), link(middle, 'target'))
            assert direct['sourceJob']['id'].startswith('gid://gitlab/Ci::Bridge/')
            for entry, name, downstream in [(original, 'child-bridge', direct), (child, 'nested', indirect)]:
                status = stage_jobs(entry)[name]
                assert status['kind'] == 'BRIDGE' and status['status']['detailsPath'] == downstream['path'], status
                assert status['source'] is None, status
                assert status['status']['action'] is None, status
            assert last['downstream']['nodes'] == []
            reports[role] = {
                'upstream_projects': [child['upstream']['project']['fullPath'] == project_paths['source'],
                                      last['upstream']['project']['fullPath'] == project_paths['target']],
                'linked_status': [{key: value for key, value in item['status'].items() if key != 'id'}
                                  for item in (direct, indirect)],
                'bridge_status': [stage_jobs(entry)[name]['status']['group']
                                  for entry, name in [(original, 'child-bridge'), (child, 'nested')]],
                'linked_actions': [[item['cancelable'], item['retryable']] for item in (direct, indirect)],
            }
        call(target_scope + '/members/' + str(member['user_id']), 'DELETE', expected=204)
        hidden = graph(source, parent, reporter)
        assert hidden['downstream']['nodes'] == []
        assert stage_jobs(hidden)['child-bridge']['status']['detailsPath'] is None
        call(target_scope + '/members', 'POST', member, 201)
        call(source_scope + '/members/' + str(member['user_id']), 'DELETE', expected=204)
        orphaned = graph(target, middle, reporter)
        assert graph(source, parent, reporter) is None
        assert orphaned['upstream'] is None, orphaned
        if ce:
            assert orphaned['sourceJob']['name'] == 'child-bridge', orphaned
        else:
            assert orphaned['sourceJob'] is None, orphaned
        return reports | {'private_target_hidden_before_grant_and_after_revoke': True,
                          'private_parent_hidden_after_revoke': True,
                          'private_source_bridge_hidden_after_revoke': not ce}
    finally:
        for project in reversed(projects):
            call(project, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='URL of the disposable pinned GitLab CE instance')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    document = git(args.upstream, 'show', 'HEAD:' + str(DOCUMENT))
    with disposable_server(args.base, prefix='f30graph-') as (root, env, base, actor, token):
        if args.base:
            code, version = api(base, token, '/version')
            assert code == 200 and version['version'] == '19.6.2' and PIN.startswith(version['revision'])
            reporter = os.environ['QA_REPORTER_TOKEN']
        else:
            reporter = smoke.run(smoke.BINARY, 'create-user', 'graph-peer', env=env).stdout.decode().strip()
        result = exercise(root, env, base, actor, token, reporter, document, ce=bool(args.base))
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
