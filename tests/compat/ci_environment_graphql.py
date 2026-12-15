"""Exercise the original CE environment query and GraphQL stop with a real Runner."""
import argparse
from base64 import urlsafe_b64decode, urlsafe_b64encode
from datetime import datetime
import json
from pathlib import Path
from statistics import median, quantiles
import time
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

CLIENT = Path('app/assets/javascripts')
ENVIRONMENT = CLIENT / 'environments/graphql'
DEPLOYMENT = CLIENT / 'deployments/graphql'
QUERY = ENVIRONMENT / 'queries/environment.query.graphql'
DETAILS = ENVIRONMENT / 'queries/environment_details.query.graphql'
DEPLOYMENT_DETAILS = DEPLOYMENT / 'queries/deployment.query.graphql'
ENVIRONMENT_FRAGMENTS = (
    ENVIRONMENT / 'fragments/deployment_job.fragment.graphql',
    CLIENT / 'graphql_shared/fragments/user.fragment.graphql',
)
DROPDOWN_QUERY = Path('app/assets/javascripts/ci/ci_environments_dropdown/graphql/queries/project_environments.query.graphql')
PAGE_QUERY = '''query EnvironmentPage($project: ID!, $after: String, $before: String,
                                      $first: Int, $last: Int, $states: [String!], $folder: String) {
    project(fullPath: $project) {
        environments(after: $after, before: $before, first: $first, last: $last, states: $states, type: $folder) {
            nodes { id name }
            edges { cursor node { id name } }
            pageInfo { hasNextPage hasPreviousPage startCursor endCursor }
        }
    }
}'''
STOP = '''mutation Stop($input: EnvironmentStopInput!) {
    environmentStop(input: $input) { clientMutationId errors environment { id name state } }
}'''
PERMISSIONS = '''query EnvironmentPermissions($project: ID!, $name: String!) {
    project(fullPath: $project) {
        environment(name: $name) {
            userPermissions { updateEnvironment destroyEnvironment stopEnvironment }
        }
    }
}'''


def original(upstream, *paths):
    return '\n'.join(git(upstream, 'show', f'HEAD:{path}') for path in paths)


def deployment_history(upstream, graphql, rest, scope, project_path, normal, jobs, pipeline, owner):
    history_query = original(upstream, DETAILS, *ENVIRONMENT_FRAGMENTS,
                             ENVIRONMENT / 'fragments/environment_protected_data.fragment.graphql')
    deployment_query = original(upstream, DEPLOYMENT_DETAILS, *ENVIRONMENT_FRAGMENTS,
                                DEPLOYMENT / 'fragments/approval_summary.fragment.graphql')
    cluster_query = original(upstream, ENVIRONMENT / 'queries/environment_cluster_agent.query.graphql')
    freeze_query = original(upstream, ENVIRONMENT / 'queries/deploy_freezes.query.graphql')
    agents_query = original(upstream, ENVIRONMENT / 'queries/user_authorized_agents.query.graphql')
    args = {'projectFullPath': project_path, 'environmentName': normal['name']}

    def project(document, params):
        response = graphql(document, params)
        assert not response.get('errors'), response
        return response['data']['project']

    deployment = rest(scope + f"/environments/{normal['id']}")['last_deployment']
    environment = project(history_query, args | {'first': 5, 'orderBy': {'createdAt': 'DESC'}})['environment']
    node, = environment['deployments']['nodes']
    job = jobs['deploy_normal']
    job_id = f"gid://gitlab/Ci::Build/{job['id']}"
    web_path = f"/{project_path}/-/jobs/{job['id']}"
    assert environment['lastDeployment'] == {'id': node['id'], 'job': {'id': job_id, 'name': job['name']}}
    assert node['id'] == f"gid://gitlab/Deployment/{deployment['id']}"
    assert node['iid'] == str(deployment['iid']) and node['status'] == 'SUCCESS' and not node['tag']
    assert node['webPath'] == f"/{project_path}/-/environments/{normal['id']}/deployments/{deployment['iid']}"
    assert node['triggerer']['username'] == owner
    assert node['commit']['id'] == f"gid://gitlab/Commit/{deployment['sha']}" and node['commit']['message']
    assert datetime.fromisoformat(node['finishedAt']) >= datetime.fromisoformat(node['createdAt'])
    assert node['job']['webPath'] == web_path and node['job']['retryPath'] == web_path + '/retry'
    assert node['job']['downstreamPipeline'] is None
    job_pipeline = node['job']['deploymentPipeline']
    assert job_pipeline['id'] == f"gid://gitlab/Ci::Pipeline/{pipeline['id']}"
    assert {row['name'] for row in job_pipeline['jobs']['nodes']} == {'cleanup_normal', 'cleanup_force'}
    assert all(row['playable'] for row in job_pipeline['jobs']['nodes'])
    assert project(cluster_query, args)['environment'] == {
        'id': environment['id'], 'deploymentsDisplayCount': '1', 'fluxResourcePath': None,
        'kubernetesNamespace': None, 'clusterAgent': None,
    }
    assert project(freeze_query, args)['environment']['deployFreezes'] == []
    assert project(agents_query, args)['userAccessAuthorizedAgents'] == {'nodes': []}

    tag = 'history-tag'
    rest(scope + '/repository/tags', 'POST', {'tag_name': tag, 'ref': deployment['sha']}, 201)
    detail = project(deployment_query, {'fullPath': project_path, 'iid': node['iid']})['deployment']
    assert detail['refPath'] == f"/{project_path}/-/tree/{deployment['ref']}"
    assert {'name': tag, 'path': f'tags/{tag}', 'webPath': f'/{project_path}/-/tags/{tag}'} in detail['tags']
    assert detail['job']['id'] == job_id and detail['userPermissions']['updateDeployment']

    external = rest(scope + '/environments', 'POST', {'name': 'external-history'}, 201)
    attempts = {}
    for status in ('success', 'failed', 'running'):
        attempts[status] = rest(scope + '/deployments', 'POST', {
            'environment': external['name'], 'sha': deployment['sha'], 'status': status,
            'ref': deployment['ref'], 'tag': False,
        }, 201)
    args['environmentName'] = external['name']
    args['orderBy'] = {'finishedAt': 'DESC'}
    args['statuses'] = ['SUCCESS', 'FAILED', 'CANCELED']

    def page(**pagination):
        return project(history_query, args | pagination)['environment']['deployments']

    first = page(first=1)
    second = page(first=1, after=first['pageInfo']['endCursor'])
    previous = page(last=1, before=second['pageInfo']['startCursor'])
    assert [entry['nodes'][0]['iid'] for entry in (first, second)] == [
        str(attempts[status]['iid']) for status in ('failed', 'success')
    ]
    assert first['pageInfo']['hasNextPage'] and not second['pageInfo']['hasNextPage']
    assert not first['pageInfo']['hasPreviousPage'] and second['pageInfo']['hasPreviousPage']
    assert previous['nodes'] == first['nodes']
    assert all(entry['nodes'][0]['job'] is None for entry in (first, second))
    for entry, status in zip((first, second), ('failed', 'success')):
        raw = entry['pageInfo']['endCursor']
        cursor = json.loads(urlsafe_b64decode(raw + '=' * (-len(raw) % 4)))
        assert cursor['id'] == str(attempts[status]['id']) and cursor['finished_at'].endswith(' +0000')
    running = project(deployment_query, {'fullPath': project_path,
                      'iid': str(attempts['running']['iid'])})['deployment']
    assert running['status'] == 'RUNNING' and running['finishedAt'] is None and running['job'] is None


def exercise(root, env, base, owner, token, args):
    label = 'environment-graphql-' + uuid4().hex[:8]
    peer_token = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'graphql-peer', env=env).stdout.decode().strip()

    def rest(path, method='GET', data=None, status=200, credential=token):
        code, body = api(base, credential, path, method, data)
        assert code == status, (path, method, code, status)
        return body

    def graphql(query, variables, credential=token):
        req = Request(base + '/api/graphql', method='POST',
                      headers={'Authorization': f'Bearer {credential}', 'Content-Type': 'application/json'},
                      data=json.dumps({'query': query, 'variables': variables}).encode())
        with urlopen(req, timeout=30) as response:
            assert response.status == 200
            return json.load(response)

    entry = rest('/projects', 'POST', {'name': label, 'visibility': 'private',
                                     'initialize_with_readme': True, 'auto_devops_enabled': False}, 201)
    project_id = entry['id']
    project_path = entry['path_with_namespace']
    scope = f'/projects/{project_id}'
    peer_id = rest('/user', credential=peer_token)['id']
    marker = b'environment-graphql-runner-verified'
    cleanup_marker = b'graphql-stop-job-verified'
    work = root / 'repo'
    smoke.git(env, 'init', '-b', label, work)
    config = {'stages': ['deploy', 'cleanup'], 'default': {'tags': [label]}}
    for kind in ('normal', 'force'):
        name = f'review/{kind}'
        config[f'deploy_{kind}'] = {
            'stage': 'deploy', 'script': [f'echo {marker.decode()}'], 'environment': {
                'name': name, 'url': 'https://review.example.invalid/', 'on_stop': f'cleanup_{kind}',
                'auto_stop_in': 'never',
            },
        }
        config[f'cleanup_{kind}'] = {
            'stage': 'cleanup', 'when': 'manual', 'environment': {'name': name, 'action': 'stop'},
            'script': ['test "$CI_ENVIRONMENT_ACTION" = stop', f'test "$GITLAB_USER_LOGIN" = "{owner}"',
                       f'echo {cleanup_marker.decode()}'],
        }
    (work / '.gitlab-ci.yml').write_text(json.dumps(config))
    smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
    smoke.git(env, '-c', 'user.name=Environment GraphQL QA', '-c', 'user.email=qa@example.invalid',
              'commit', '-m', 'Run GraphQL environment stop operations', cwd=work)

    try:
        smoke.git(env, 'push', base + '/' + project_path + '.git', 'HEAD:refs/heads/' + label,
                  cwd=work, credentials=smoke.auth(owner, token))
        run_job(root, env, base, token, project_id, label, label, args.runner,
                {'deploy_normal', 'deploy_force'}, trace_marker=marker)
        pipeline, = rest(scope + f'/pipelines?ref={label}&source=push')

        def jobs():
            return {job['name']: job for job in rest(scope + f"/pipelines/{pipeline['id']}/jobs")}

        rows = {row['name']: row for row in rest(scope + '/environments')}
        normal, force = (rows[f'review/{key}'] for key in ('normal', 'force'))
        paths = {key: scope + f"/environments/{row['id']}" for key, row in [('normal', normal), ('force', force)]}

        query = original(args.upstream, QUERY)
        params = {'projectFullPath': project_path, 'environmentName': 'review/normal'}
        def gid(row):
            return f"gid://gitlab/Environment/{row['id']}"

        expected = {'data': {'project': {'id': f'gid://gitlab/Project/{project_id}', 'environment': {
            'id': gid(normal), 'name': 'review/normal', 'description': None, 'externalUrl': 'https://review.example.invalid/',
            'kubernetesNamespace': None, 'fluxResourcePath': None, 'clusterAgent': None,
        }}}}
        assert graphql(query, params) == expected
        missing = graphql(query, params | {'environmentName': 'missing'})
        assert missing['data']['project']['environment'] is None and 'errors' not in missing
        assert graphql(query, params, peer_token) == {'data': {'project': None}}
        if args.deployment_history:
            deployment_history(args.upstream, graphql, rest, scope, project_path, normal, jobs(), pipeline, owner)

        def stop(row, force_value, credential=token):
            return graphql(STOP, {'input': {'id': gid(row), 'force': force_value,
                                            'clientMutationId': 'qa-stop'}}, credential)

        def refused(response):
            assert response['data'] == {'environmentStop': None}, response
            errors = [error['message'] for error in response.get('errors', [])]
            assert len(errors) == 1 and ('permission' in errors[0] or 'access' in errors[0]), response
            return errors[0]

        outsider = refused(stop(normal, False, peer_token))
        rest(scope + '/members', 'POST', {'user_id': peer_id, 'access_level': 20}, 201)
        assert graphql(query, params, peer_token) == expected

        def permissions(row, credential):
            payload = graphql(PERMISSIONS, {'project': project_path, 'name': row['name']}, credential)
            assert not payload.get('errors'), payload
            return payload['data']['project']['environment']['userPermissions']

        if args.deployment_history:
            assert permissions(normal, peer_token) == dict.fromkeys(
                ('updateEnvironment', 'destroyEnvironment', 'stopEnvironment'), False)
        reporter = refused(stop(normal, False, peer_token))
        assert outsider == reporter
        assert rest(paths['normal'])['state'] == 'available'

        def page_of(**params):
            response = graphql(PAGE_QUERY, {'project': project_path} | params, peer_token)
            assert 'errors' not in response, response
            page = response['data']['project']['environments']
            assert page['nodes'] == [edge['node'] for edge in page['edges']]
            return page

        if args.list_environments:
            dropdown = original(args.upstream, DROPDOWN_QUERY)
            dropdown_result = graphql(dropdown, {'fullPath': project_path, 'first': 1, 'search': 'Nor'}, peer_token)
            assert dropdown_result == {'data': {'project': {'id': f'gid://gitlab/Project/{project_id}',
                'environments': {'nodes': [{'id': gid(normal), 'name': 'review/normal'}]}}}}, dropdown_result
            first = page_of(first=1, states=['available'], folder='review')
            assert len(first['nodes']) == 1 and first['pageInfo']['hasNextPage'], first
            assert not first['pageInfo']['hasPreviousPage']
            second = page_of(first=1, after=first['pageInfo']['endCursor'], folder='review')
            assert len(second['nodes']) == 1 and not second['pageInfo']['hasNextPage'], second
            assert second['pageInfo']['hasPreviousPage'], second
            ordered = sorted((normal, force), key=lambda row: row['id'], reverse=True)
            assert [row['id'] for row in first['nodes'] + second['nodes']] == [gid(row) for row in ordered]
            for page, row in zip((first, second), ordered):
                key = json.dumps({'id': str(row['id'])}, separators=(',', ':')).encode()
                assert page['pageInfo']['endCursor'] == urlsafe_b64encode(key).rstrip(b'=').decode()
            previous = page_of(last=1, before=second['pageInfo']['startCursor'], folder='review')
            assert previous['nodes'] == first['nodes']
            assert page_of(first=2, folder='missing')['nodes'] == []

        rest(scope + f'/members/{peer_id}', 'PUT', {'access_level': 30})
        if args.deployment_history:
            assert permissions(normal, peer_token) == {
                'updateEnvironment': True, 'destroyEnvironment': False, 'stopEnvironment': True,
            }
        for row, key, force_value, credential, state in (
                (normal, 'normal', False, peer_token, 'stopping'), (force, 'force', True, token, 'stopped')):
            response = stop(row, force_value, credential)
            assert response == {'data': {'environmentStop': {'clientMutationId': 'qa-stop', 'errors': [],
                'environment': {'id': gid(row), 'name': 'review/' + key, 'state': state}}}}, response
            assert rest(paths[key])['state'] == state

        wait_for(lambda: jobs()['cleanup_normal']['status'] == 'pending', 'GraphQL stop did not queue the job')
        assert jobs()['cleanup_force']['status'] == 'manual'
        if args.deployment_history:
            assert permissions(force, token) == dict.fromkeys(
                ('updateEnvironment', 'destroyEnvironment', 'stopEnvironment'), True)
        if args.list_environments:
            assert page_of(first=5, states=['stopped'])['nodes'] == [{'id': gid(force), 'name': 'review/force'}]
        run_job(root, env, base, token, project_id, label, label, args.runner,
                {'cleanup_normal'}, trace_marker=cleanup_marker)
        wait_for(lambda: rest(paths['normal'])['state'] == 'stopped', 'Runner did not finish GraphQL stop')
        assert jobs()['cleanup_normal']['user']['username'] == owner
        report = {'unchanged_ce_query_reads_native_environment': True,
                  'invalid_environment_and_private_project_not_disclosed': True,
                  'reporter_reads_but_cannot_stop': True, 'normal_and_forced_stop_match_rest': True,
                  'official_runner_finishes_only_the_normal_stop_as_pipeline_author': True,
                  'denial_message': reporter}
        if args.list_environments:
            report['unchanged_dropdown_query_and_cursor_filters'] = True
        if args.deployment_history:
            report['unchanged_deployment_queries_and_finished_history_cursor'] = True
        if args.query_samples:
            samples = []
            for _ in range(3 + args.query_samples):
                start = time.perf_counter_ns()
                actual = graphql(query, params)
                samples.append((time.perf_counter_ns() - start) / 1e6)
                assert actual == expected
            samples = samples[3:]
            report['query_http_ms'] = {'samples': len(samples), 'warmups': 3, 'p50': round(median(samples), 2),
                                       'p95': round(quantiles(samples, n=20, method='inclusive')[18], 2)}
        return report
    finally:
        rest(scope, 'DELETE', status=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with owner and peer credentials')
    for name in ('upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--query-samples', type=int, default=0, choices=[0, *range(2, 51)])
    parser.add_argument('--list-environments', action='store_true')
    parser.add_argument('--deployment-history', action='store_true')
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    git(args.upstream, 'diff', '--quiet', 'HEAD', '--', QUERY, DROPDOWN_QUERY)
    with disposable_server(args.base, prefix='environment-graphql-') as (root, env, base, owner, token):
        result = exercise(root, env, base, owner, token, args)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
