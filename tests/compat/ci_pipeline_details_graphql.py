"""Compare the original pipeline results graph after real Runner execution."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import tempfile
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_pipeline_inputs import request
from ci_pipeline_needs_graphql import MARKER, fixture
from ci_rules import run_job
from run import PIN, git, server, smoke

DOCUMENT = Path('app/graphql/queries/pipelines/get_pipeline_details.query.graphql')
JOBS = {'assemble', 'independent', 'verify'}
SHARDS = {'shard 1/2', 'shard 2/2'}


@contextmanager
def project_fixture(root, env, base, owner, label, shards):
    with fixture(root, env, base, owner, label) as (project, scope, call, pipeline):
        if shards:
            call(scope + f"/pipelines/{pipeline['id']}/cancel", 'POST')
            work = root / label
            with (work / '.gitlab-ci.yml').open('a') as config:
                for job in sorted(SHARDS):
                    config.write(f"\n'{job}':\n  stage: check\n  script: ['echo {MARKER.decode()}']\n")
            smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
            smoke.git(env, '-c', 'user.name=Pipeline Details QA', '-c', 'user.email=qa@example.invalid',
                      'commit', '-m', 'Add jobs with numbered shard names', cwd=work)
            sha = git(work, 'rev-parse', 'HEAD')
            remote = base + '/' + project['path_with_namespace'] + '.git'
            smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', cwd=work,
                      credentials=smoke.auth(owner['username'], owner['token']))
            wait_for(lambda: call(scope + '/repository/branches/main')['commit']['id'] == sha,
                     'new fixture commit was not visible')
            pipeline = call(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
            assert pipeline['source'] == 'api' and pipeline['sha'] == sha
        yield project, scope, call, pipeline


def graphql(base, token, document, path, iid):
    request = Request(base + '/api/graphql', method='POST', headers={
        'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json',
    }, data=json.dumps({'query': document, 'operationName': 'getPipelineDetails',
                        'variables': {'projectPath': path, 'iid': str(iid)}}).encode())
    with urlopen(request, timeout=30) as response:
        assert response.status == 200
        result = json.load(response)
    assert not result.get('errors'), result
    return result['data']['project']


def gid_id(value, model):
    prefix = f'gid://gitlab/{model}/'
    assert value.startswith(prefix) and value[len(prefix):], value
    return value[len(prefix):]


def normalize(observed, shards):
    metadata = observed['metadata']
    jobs = {job['name']: job for job in observed['jobs']}
    common_status = {'group': 'success', 'icon': 'status_success', 'label': 'passed', 'text': 'Passed'}
    required_groups = [['assemble'], ['independent', 'shard', 'verify'] if shards else ['independent', 'verify']]
    for role in ('owner', 'reporter'):
        project = observed[role]
        pipeline = project['pipeline']
        assert gid_id(project['id'], 'Project') == str(metadata['project_id'])
        assert gid_id(pipeline['id'], 'Ci::Pipeline') == str(metadata['pipeline_id'])
        assert pipeline['iid'] == str(metadata['iid'])
        assert pipeline['usesNeeds'] is True and pipeline['upstream'] is None
        assert pipeline['downstream'] == {'nodes': []}
        project['id'] = 'gid://gitlab/Project/<project>'
        pipeline['id'] = 'gid://gitlab/Ci::Pipeline/<pipeline>'

        stages = pipeline['stages']['nodes']
        assert [stage['name'] for stage in stages] == ['setup', 'check'], stages
        assert [[group['name'] for group in stage['groups']['nodes']] for stage in stages] == required_groups
        for stage in stages:
            stage_id = gid_id(stage['id'], 'Ci::Stage')
            stage_name = stage['name']
            assert stage['status'] == {'id': f'success-{stage_id}-{stage_id}', 'action': None}
            stage['id'] = f'gid://gitlab/Ci::Stage/<{stage_name} stage>'
            stage['status']['id'] = 'success-<stage>-<stage>'
            for group in stage['groups']['nodes']:
                group_id = gid_id(group['id'], 'Ci::Group')
                assert group_id == f"{stage_id}-{group['name']}"
                entries = group['jobs']['nodes']
                expected = ('shard 1/2', 'shard 2/2') if group['name'] == 'shard' else (group['name'],)
                assert [job['name'] for job in entries] == list(expected)
                assert group['size'] == len(expected)
                subject = jobs[expected[0]]['id'] if len(expected) == 1 else group_id
                assert group['status'] == common_status | {'id': f'success-{subject}-{group_id}'}
                group['id'] = f"gid://gitlab/Ci::Group/<stage>-{group['name']}"
                group['status']['id'] = 'success-<job>-<group>' if len(expected) == 1 else 'success-<group>-<group>'

                for job in entries:
                    actual = jobs[job['name']]
                    job_id = actual['id']
                    assert actual['stage'] == stage_name and actual['status'] == 'success'
                    assert gid_id(job['id'], 'Ci::Build') == str(job_id)
                    assert job['kind'] == 'BUILD' and job['source'] == metadata['source']
                    assert job['scheduled'] is False and job['scheduledAt'] is None
                    path = f"/{metadata['path']}/-/jobs/{job_id}"
                    action = {'id': f'Ci::BuildPresenter-success-{job_id}', 'buttonTitle': 'Run this job again',
                              'confirmationMessage': None, 'icon': 'retry', 'path': path + '/retry',
                              'title': 'Run again'} if role == 'owner' else None
                    status = job['status']
                    assert status == common_status | {'id': f'success-{job_id}-{job_id}', 'hasDetails': True,
                                                       'detailsPath': path, 'deploymentDetailsPath': None,
                                                       'tooltip': 'passed', 'action': action}, status
                    job['id'] = 'gid://gitlab/Ci::Build/<job>'
                    status['id'] = 'success-<job>-<job>'
                    status['detailsPath'] = '/<project>/-/jobs/<job>'
                    if action:
                        status['action']['id'] = 'Ci::BuildPresenter-success-<job>'
                        status['action']['path'] = '/<project>/-/jobs/<job>/retry'

    return {'upstream': PIN, 'git_commit': metadata['sha'], 'official_runner_successful_jobs': len(jobs),
            'nonmember_hidden_before_reporter_grant': True,
            'reporter_has_job_details_without_owner_retry_actions': True,
            'original_query_normalized': {role: observed[role] for role in ('owner', 'reporter')}}


def exercise(root, env, base, owner, reporter, document, args):
    label = args.label or 'pipeline-details-graph-' + uuid4().hex[:8]
    env = env | dict.fromkeys(('GIT_AUTHOR_DATE', 'GIT_COMMITTER_DATE'), '2026-11-27T00:00:00Z')
    with project_fixture(root, env, base, owner, label, args.with_shards) as (project, scope, call, pipeline):
        path = project['path_with_namespace']
        iid = pipeline['iid']
        assert graphql(base, reporter['token'], document, path, iid) is None
        call(scope + '/members', 'POST', {'user_id': reporter['user_id'], 'access_level': 20}, 201)
        expected = JOBS | SHARDS if args.with_shards else JOBS
        run_job(root, env, base, owner['token'], project['id'], 'main', label, args.runner,
                expected, trace_marker=MARKER, pipeline_source='api')
        detail = scope + f"/pipelines/{pipeline['id']}"
        wait_for(lambda: call(detail)['status'] == 'success', 'pipeline did not reach success')
        jobs = call(detail + '/jobs')
        assert {job['name'] for job in jobs if job['status'] == 'success'} == expected
        observed = {'metadata': {'project_id': project['id'], 'path': path, 'pipeline_id': pipeline['id'],
                                 'iid': iid, 'sha': pipeline['sha'], 'source': pipeline['source']},
                    'jobs': [{key: job[key] for key in ('id', 'name', 'stage', 'status')} for job in jobs]}
        for role, actor in (('owner', owner), ('reporter', reporter)):
            observed[role] = graphql(base, actor['token'], document, path, iid)
        if args.raw_output:
            args.raw_output.write_text(json.dumps(observed, indent=2, sort_keys=True) + '\n')
        return normalize(observed, args.with_shards)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ce', type=Path, help='Private CE owner and Reporter credentials')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--raw-output', type=Path)
    parser.add_argument('--with-shards', action='store_true')
    parser.add_argument('--label')
    args = parser.parse_args()
    assert not args.label or re.fullmatch(r'pipeline-details-graph-[a-f0-9]{8}', args.label)
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert git(args.upstream, 'diff', 'HEAD', '--', str(DOCUMENT)) == ''
    document = (args.upstream / DOCUMENT).read_text()
    env = os.environ.copy()
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        if args.ce:
            credentials = json.loads(args.ce.read_text().splitlines()[-1])
            owner, reporter = credentials['owner'], credentials['reporter']
            result = exercise(root, env, owner['base'], owner, reporter, document, args)
        else:
            with server(root, env, None) as (base, actor, token):
                peer = smoke.run(smoke.BINARY, 'create-user', 'detail-graph-reporter', env=env).stdout.decode().strip()
                status, body = request(base, peer, '/user')
                assert status == 200
                result = exercise(root, env, base, {'username': actor, 'token': token},
                                  {'token': peer, 'user_id': json.loads(body)['id']}, document, args)
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
