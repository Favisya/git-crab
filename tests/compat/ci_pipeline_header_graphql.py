"""Compare the original pipeline header query on successful Runner pipelines."""
import argparse
from datetime import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_pipeline_details_graphql import JOBS, MARKER, project_fixture
from ci_pipeline_inputs import request
from ci_rules import run_job
from run import PIN, git, server, smoke

HEADER = Path('app/assets/javascripts/ci/pipeline_details/header/graphql')
QUERY = HEADER / 'queries/get_pipeline_header_data.query.graphql'
FRAGMENT = HEADER / 'fragments/pipeline_header.fragment.graphql'
STATUS = {'emoji': 'coffee', 'message': 'Working on CI'}
SUCCESS_FAVICON_SHA = '8451333011eee8ce9f2ab25dc487fe24a8758c694827a582f17f42b0a90446a2'
SUCCESS_FAVICON = f'/assets/ci_favicons/favicon_status_success-{SUCCESS_FAVICON_SHA}.png'


def original_document(upstream):
    assert git(upstream, 'rev-parse', 'HEAD') == PIN
    assert git(upstream, 'diff', 'HEAD', '--', str(QUERY), str(FRAGMENT)) == ''
    # The webpack #import remains a GraphQL comment in the assembled document.
    return (upstream / QUERY).read_text() + '\n' + (upstream / FRAGMENT).read_text()


def graphql(base, token, document, path, iid):
    request = Request(base + '/api/graphql', method='POST', headers={
        'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json',
    }, data=json.dumps({'query': document, 'operationName': 'getPipelineHeaderData',
                        'variables': {'fullPath': path, 'iid': str(iid)}}).encode())
    with urlopen(request, timeout=30) as response:
        assert response.status == 200
        result = json.load(response)
    assert not result.get('errors'), result
    return result['data']['project']


def parse_timestamp(value):
    return datetime.fromisoformat(value)


def duration_in_jobs(jobs):
    intervals = sorted((parse_timestamp(job['started_at']), parse_timestamp(job['finished_at'])) for job in jobs)
    first, last = intervals[0]
    elapsed = 0.0
    for start, end in intervals[1:]:
        if start <= last:
            last = max(last, end)
        else:
            elapsed += (last - first).total_seconds()
            first, last = start, end
    return int(elapsed + (last - first).total_seconds())


def validate_times(header, pipeline, jobs):
    for key in ('createdAt', 'finishedAt'):
        assert re.fullmatch(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ', header[key]), header[key]
    created, finished = (parse_timestamp(header[key]) for key in ('createdAt', 'finishedAt'))
    started = min(parse_timestamp(job['started_at']) for job in jobs)
    created_at = parse_timestamp(pipeline['created_at'])
    assert created == created_at.replace(microsecond=0)
    assert finished >= created
    assert abs((finished - max(parse_timestamp(job['finished_at']) for job in jobs)).total_seconds()) < 2
    if 'finished_at' in pipeline:
        assert finished == parse_timestamp(pipeline['finished_at']).replace(microsecond=0)
    assert type(header['duration']) is int and header['duration'] >= 0
    assert header['duration'] == duration_in_jobs(jobs), (header, jobs)
    if 'duration' in pipeline:
        assert header['duration'] == pipeline['duration']
    expected_queue = (started - created_at).total_seconds()
    queued = header['queuedDuration']
    if 'queued_duration' in pipeline:
        assert queued == pipeline['queued_duration']
    if queued is None:
        assert 0 <= expected_queue < 1, expected_queue
    else:
        assert type(queued) in (int, float) and queued >= 1, queued
        assert abs(queued - expected_queue) < 1, (queued, expected_queue)


def normalize(observed, stock):
    pipeline, actor, commit = (observed[key] for key in ('pipeline', 'actor', 'commit'))
    project_id, path, base = (observed[key] for key in ('project_id', 'path', 'base'))
    number, sha = pipeline['id'], pipeline['sha']
    jobs = observed['jobs']
    assert pipeline['status'] == 'success' and pipeline['source'] == 'api'
    assert {job['name'] for job in jobs} == JOBS and all(job['status'] == 'success' for job in jobs)
    assert observed['actor_status'] == STATUS
    username = actor['username']
    for role in ('owner', 'reporter'):
        project = observed[role]
        header = project['pipeline']
        assert project['id'] == f'gid://gitlab/Project/{project_id}'
        assert header['id'] == f'gid://gitlab/Ci::Pipeline/{number}' and header['iid'] == str(pipeline['iid'])
        assert header['userPermissions'] == dict.fromkeys(
            ('cancelPipeline', 'destroyPipeline', 'updatePipeline'), role == 'owner')
        assert header['commit'] == {'id': f'gid://gitlab/Commit/{sha}', 'sha': sha, 'shortId': sha[:8],
                                    'title': commit['title'], 'webPath': f'/{path}/-/commit/{sha}'}
        assert header['commitTitle'] == commit['title']
        assert header['detailedStatus'] == {
            'id': f'success-{number}-{number}', 'detailsPath': f'/{path}/-/pipelines/{number}',
            'icon': 'status_success', 'text': 'Passed', 'favicon': SUCCESS_FAVICON,
        }
        profile = dict(header['user'])
        avatar = profile.pop('avatarUrl')
        if stock:
            assert re.fullmatch(r'https://www\.gravatar\.com/avatar/[\da-f]{64}\?s=80&d=identicon', avatar)
            assert avatar == actor['avatar_url']
        else:
            avatar_path = f"/api/v4/users/{actor['id']}/avatar"
            assert avatar == actor['avatar_url'] == base + avatar_path, avatar
        assert profile == {'id': f"gid://gitlab/User/{actor['id']}", 'name': actor['name'],
                           'username': username, 'webPath': '/' + username, 'webUrl': base + '/' + username,
                           'email': None, 'status': STATUS}, profile
        validate_times(header, pipeline, jobs)

        assert header['refText'] == f'In <a class="ref-container gl-link" href="/{path}/-/commits/main">main</a>'
        expected = {'status': 'SUCCESS', 'configSource': 'REPOSITORY_SOURCE', 'errorMessages': {'nodes': []},
                    'ref': 'main', 'type': 'branch', 'source': 'api', 'triggeredByPath': '', 'name': None,
                    'totalJobs': len(jobs), 'failureReason': None, 'mergeRequest': None,
                    'mergeRequestEventType': None, 'latest': True, 'complete': True,
                    'retryable': False, 'cancelable': False, 'stuck': False, 'child': False, 'trigger': False}
        assert {key: header[key] for key in expected} == expected, header

        project['id'] = 'gid://gitlab/Project/<project>'
        header['id'] = 'gid://gitlab/Ci::Pipeline/<pipeline>'
        header['detailedStatus']['detailsPath'] = '/<project>/-/pipelines/<pipeline>'
        header['detailedStatus']['id'] = 'success-<pipeline>-<pipeline>'
        header['commit']['webPath'] = f'/<project>/-/commit/{sha}'
        header['refText'] = header['refText'].replace('/' + path + '/', '/<project>/')
        header['user'].update({'id': 'gid://gitlab/User/<user>', 'name': '<profile name>',
                               'username': '<username>', 'webPath': '/<username>', 'webUrl': '<base>/<username>',
                               'avatarUrl': '<validated service avatar>'})
        for field in ('createdAt', 'finishedAt', 'duration', 'queuedDuration'):
            header[field] = '<validated run time>'
    assert observed['old_pipeline_after_branch_move']['latest'] is False
    assert observed['old_pipeline_after_branch_move']['commitTitle'] == commit['title']
    return {'upstream': PIN, 'git_commit': sha, 'official_runner_successful_jobs': len(jobs),
            'latest_from_live_git_ref': True, 'success_favicon_sha256': SUCCESS_FAVICON_SHA,
            'nonmember_hidden_before_reporter_grant': True,
            'original_query_normalized': {role: observed[role] for role in ('owner', 'reporter')}}


def exercise(root, env, base, owner, reporter, args, document):
    label = args.label or 'pipeline-header-' + uuid4().hex[:8]
    env = env | dict.fromkeys(('GIT_AUTHOR_DATE', 'GIT_COMMITTER_DATE'), '2026-11-27T00:00:00Z')
    with project_fixture(root, env, base, owner, label, False) as (project, scope, call, pipeline):
        call('/user/status', 'PUT', STATUS)
        path = project['path_with_namespace']
        iid = pipeline['iid']
        assert graphql(base, reporter['token'], document, path, iid) is None
        call(scope + '/members', 'POST', {'user_id': reporter['user_id'], 'access_level': 20}, 201)
        run_job(root, env, base, owner['token'], project['id'], 'main', label, args.runner,
                JOBS, trace_marker=MARKER, pipeline_source='api')
        pipeline_path = scope + f"/pipelines/{pipeline['id']}"
        wait_for(lambda: call(pipeline_path)['status'] == 'success', 'pipeline did not reach success')
        actor = call('/user')
        status = call('/user/status')
        observed = {'base': base, 'project_id': project['id'], 'path': path,
                    'pipeline': call(pipeline_path),
                    'actor': {key: actor[key] for key in ('id', 'name', 'username', 'avatar_url')},
                    'actor_status': {key: status[key] for key in STATUS},
                    'jobs': [{key: job[key] for key in ('name', 'status', 'started_at', 'finished_at')}
                             for job in call(pipeline_path + '/jobs')],
                    'commit': call(scope + f"/repository/commits/{pipeline['sha']}")}
        for role, actor in (('owner', owner), ('reporter', reporter)):
            observed[role] = graphql(base, actor['token'], document, path, iid)
        with urlopen(base + SUCCESS_FAVICON, timeout=10) as response:
            assert response.status == 200 and response.headers.get_content_type() == 'image/png'
            assert hashlib.sha256(response.read(65_537)).hexdigest() == SUCCESS_FAVICON_SHA
        work = root / label
        smoke.git(env, '-c', 'user.name=Pipeline Header QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '--allow-empty', '-m', 'Advance the branch after a completed pipeline', cwd=work)
        next_sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + path + '.git', 'HEAD:refs/heads/main', cwd=work,
                  credentials=smoke.auth(owner['username'], owner['token']))
        wait_for(lambda: call(scope + '/repository/branches/main')['commit']['id'] == next_sha,
                 'new fixture commit was not visible')
        old_header = graphql(base, reporter['token'], document, path, iid)['pipeline']
        observed['old_pipeline_after_branch_move'] = {key: old_header[key] for key in ('latest', 'commitTitle')}
        if args.raw_output:
            args.raw_output.write_text(json.dumps(observed, indent=2, sort_keys=True) + '\n')
        return normalize(observed, bool(args.ce))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ce', type=Path, help='Private CE owner and Reporter credentials')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--raw-output', type=Path)
    parser.add_argument('--label')
    args = parser.parse_args()
    assert not args.label or re.fullmatch(r'pipeline-header-[a-f0-9]{8}', args.label)
    document = original_document(args.upstream)
    env = os.environ.copy()
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        if args.ce:
            credentials = json.loads(args.ce.read_text().splitlines()[-1])
            owner, reporter = credentials['owner'], credentials['reporter']
            result = exercise(root, env, owner['base'], owner, reporter, args, document)
        else:
            with server(root, env, None) as (base, actor, token):
                peer = smoke.run(smoke.BINARY, 'create-user', 'header-reporter', env=env).stdout.decode().strip()
                status, body = request(base, peer, '/user')
                assert status == 200
                result = exercise(root, env, base, {'username': actor, 'token': token},
                                  {'token': peer, 'user_id': json.loads(body)['id']}, args, document)
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
