"""Compare the original CE pipeline graph dependency query with Forge."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import tempfile
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_pipeline_inputs import request
from ci_rules import run_job
from run import PIN, git, server, smoke

DOCUMENT = Path('app/graphql/queries/pipelines/get_pipeline_needs.query.graphql')
MARKER = b'pipeline-dependency-graph-runner'


@contextmanager
def fixture(root, env, base, owner, label):
    def call(path, method='GET', payload=None, expected=200, token=owner['token']):
        status, body = request(base, token, path, method, payload)
        assert status == expected, (method, path, status, body[:400])
        return json.loads(body) if body else None

    project = call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                        'auto_devops_enabled': False, 'default_branch': 'main'}, 201)
    scope = f"/projects/{project['id']}"
    try:
        work = root / label
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(f"""\
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
stages: [setup, check]
default:
  tags: ['{label}']
assemble:
  stage: setup
  script: ['echo {MARKER.decode()}']
independent:
  stage: check
  needs: []
  script: ['echo {MARKER.decode()}']
verify:
  stage: check
  needs: [assemble]
  script: ['echo {MARKER.decode()}']
""")
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Dependency Graph QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Pipeline dependency graph fixture', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  'HEAD:refs/heads/main', cwd=work, credentials=smoke.auth(owner['username'], owner['token']))
        wait_for(lambda: request(base, owner['token'], scope + '/repository/branches/main')[0] == 200,
                 'branch was not visible')
        pipeline = call(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
        assert pipeline['source'] == 'api' and pipeline['sha'] == sha
        yield project, scope, call, pipeline
    finally:
        call(scope, 'DELETE', expected=202)


def graphql(base, reporter, document, path, iid):
    req = Request(base + '/api/graphql', method='POST', headers={
        'Authorization': 'Bearer ' + reporter, 'Content-Type': 'application/json',
    }, data=json.dumps({'query': document, 'operationName': 'getPipelineNeeds',
                        'variables': {'projectPath': path, 'iid': str(iid)}}).encode())
    with urlopen(req, timeout=25) as response:
        assert response.status == 200
        result = json.load(response)
    assert not result.get('errors'), result
    return result['data']['project']


def graph(pipeline):
    stages = []
    identifiers = {}
    for stage in pipeline['stages']['nodes']:
        assert stage['id'].startswith('gid://gitlab/Ci::Stage/'), stage
        stage_groups = []
        for group in stage['groups']['nodes']:
            assert isinstance(group['id'], str) and group['id'], group
            jobs = []
            for job in group['jobs']['nodes']:
                assert job['id'].startswith('gid://gitlab/Ci::Build/'), job
                identifiers[job['name']] = int(job['id'].rsplit('/', 1)[1])
                names = []
                for need in job['needs']['nodes']:
                    assert need['id'].startswith('gid://gitlab/Ci::BuildNeed/'), need
                    names.append(need['name'])
                jobs.append({'name': job['name'], 'scheduling': job['schedulingType'], 'needs': names})
            stage_groups.append(jobs)
        stages.append(stage_groups)
    return stages, identifiers


def exercise(root, env, base, owner, reporter, document, runner):
    nonce = uuid4().hex[:8]
    label = 'pipeline-needs-graph-' + nonce
    with fixture(root, env, base, owner, label + '-primer'):
        with fixture(root, env, base, owner, label) as (project, scope, call, pipeline):
            path = project['path_with_namespace']
            token = reporter['token']
            iid = pipeline['iid']
            assert pipeline['id'] != iid, pipeline
            assert graphql(base, token, document, path, iid) is None
            call(scope + '/members', 'POST', {'user_id': reporter['user_id'], 'access_level': 20}, 201)

            def read_graph():
                row = graphql(base, token, document, path, iid)
                assert row['id'] == f"gid://gitlab/Project/{project['id']}"
                assert row['pipeline']['id'] == f"gid://gitlab/Ci::Pipeline/{pipeline['id']}"
                return graph(row['pipeline'])

            [initial, ids] = read_graph()
            assert initial == [
                [[{'name': 'assemble', 'scheduling': 'stage', 'needs': []}]],
                [[{'name': 'independent', 'scheduling': 'dag', 'needs': []}],
                 [{'name': 'verify', 'scheduling': 'dag', 'needs': ['assemble']}]],
            ], initial
            assert graphql(base, token, document, path, pipeline['id'])['pipeline'] is None

            run_job(root, env, base, owner['token'], project['id'], 'main', label, runner,
                    set(ids), trace_marker=MARKER, pipeline_source='api')
            retried = call(scope + f"/jobs/{ids['verify']}/retry", 'POST', expected=201)
            after, current = read_graph()
            assert after == initial and current == ids | {'verify': retried['id']}
            assert current['verify'] != ids['verify']
            return {'upstream': PIN, 'normalized_stage_job_needs_graph': after,
                    'reporter_allowed_and_nonmember_hidden': True,
                    'project_local_iid_distinct_from_global_id': True,
                    'latest_retry_attempt_replaced_job_id': True, 'official_runner_successful_jobs': 3}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ce', type=Path, help='Private CE owner and Reporter credentials')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert git(args.upstream, 'diff', 'HEAD', '--', str(DOCUMENT)) == ''
    document = (args.upstream / DOCUMENT).read_text()
    env = os.environ.copy()
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        if args.ce:
            credentials = json.loads(args.ce.read_text().splitlines()[-1])
            owner, reporter = credentials['owner'], credentials['reporter']
            result = exercise(root, env, owner['base'], owner, reporter, document, args.runner)
        else:
            with server(root, env, None) as (base, actor, token):
                peer = smoke.run(smoke.BINARY, 'create-user', 'graph-reporter', env=env).stdout.decode().strip()
                status, body = request(base, peer, '/user')
                assert status == 200
                result = exercise(root, env, base, {'username': actor, 'token': token},
                                  {'token': peer, 'user_id': json.loads(body)['id']}, document, args.runner)
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
