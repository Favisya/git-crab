"""Compare numeric parallel workers and matrix dependencies with GitLab CE."""

import argparse
import json
import os
from pathlib import Path
import re
from uuid import uuid4

from ci_deployments import wait_for
from ci_pipeline_needs_graphql import DOCUMENT, graphql
from ci_rules import run_job
from run import PIN, api, disposable_server, git, smoke


def exercise(root, env, base, actor, token, document, runner):
    label = 'ci-parallel-' + uuid4().hex[:8]
    runner_tag = 'ci-parallel-worker'
    env = env | dict.fromkeys(('GIT_AUTHOR_DATE', 'GIT_COMMITTER_DATE'), '2026-12-06T00:00:00Z')
    code, project = api(base, token, '/projects', 'POST', {
        'name': label, 'visibility': 'private', 'auto_devops_enabled': False,
        'default_branch': 'main',
    })
    assert code == 201, code
    scope = f"/projects/{project['id']}"

    def call(suffix, method='GET', payload=None, expected=200):
        code, result = api(base, token, scope + suffix, method, payload)
        assert code == expected, (method, suffix, code, expected)
        return result

    try:
        work = root / 'work'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(f'''\
spec:
  inputs:
    marker:
      default: parallel
---
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
default:
  tags: ['{runner_tag}']
stages: [build, test]
.matrix:
  parallel:
    matrix:
      - OS: [linux]
        ARCH: [amd64, arm64]
      - OS: macos
        ARCH: arm64
split:
  stage: build
  parallel: 3
  script: ['echo "$[[ inputs.marker ]]:$CI_JOB_GROUP_NAME:$CI_NODE_INDEX:$CI_NODE_TOTAL"']
build:
  extends: .matrix
  stage: build
  script: ['mkdir -p $OS', 'echo "$ARCH" > "$OS/$ARCH"',
           'echo "parallel:$CI_JOB_GROUP_NAME:$CI_NODE_INDEX:$CI_NODE_TOTAL:$OS:$ARCH"']
  artifacts:
    paths: ['$OS/$ARCH']
verify:
  extends: .matrix
  rules:
    - if: '$OS == "linux"'
  needs:
    - job: build
      parallel:
        matrix:
          - OS: ['$[[ matrix.OS ]]']
            ARCH: ['$[[ matrix.ARCH ]]']
  script: ['test "$(cat "$OS/$ARCH")" = "$ARCH"',
           'test "$(find "$OS" -type f | wc -l)" = 1',
           'echo "parallel:$CI_JOB_GROUP_NAME:$CI_NODE_INDEX:$CI_NODE_TOTAL:$OS:$ARCH"']
joined:
  needs:
    - job: split
      artifacts: false
    - build
  script: ['test "$(cat linux/amd64)" = amd64', 'test "$(cat linux/arm64)" = arm64',
           'test "$(cat macos/arm64)" = arm64',
           'echo "parallel:$CI_JOB_GROUP_NAME:${{CI_NODE_INDEX-unset}}:$CI_NODE_TOTAL"']
single:
  parallel: 1
  needs: []
  script: ['echo "parallel:$CI_JOB_GROUP_NAME:$CI_NODE_INDEX:$CI_NODE_TOTAL"']
''')
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=CI QA', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Parallel runner fixture', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  'HEAD:refs/heads/main', cwd=work, credentials=smoke.auth(actor, token))
        wait_for(lambda: api(base, token, scope + '/repository/branches/main')[0] == 200,
                 'branch was not visible')
        pipeline = call('/pipeline', 'POST', {'ref': 'main'}, 201)
        assert (pipeline['sha'], pipeline['source']) == (sha, 'api'), pipeline
        path = f"/pipelines/{pipeline['id']}"
        graph_document = document.replace('id\n          groups', 'id\n          name\n          groups').replace(
            'id\n              jobs', 'id\n              name\n              jobs')
        stages = graphql(base, token, graph_document, project['path_with_namespace'], pipeline['iid'])[
            'pipeline']['stages']['nodes']
        graph = {
            job['name']: [stage['name'], group['name'], job['schedulingType'],
                          sorted(need['name'] for need in job['needs']['nodes'])]
            for stage in stages for group in stage['groups']['nodes'] for job in group['jobs']['nodes']
        }
        splits = {f'split {index}/3' for index in range(1, 4)}
        builds = {'build: [linux, amd64]', 'build: [linux, arm64]', 'build: [macos, arm64]'}
        verifies = {'verify: [linux, amd64]', 'verify: [linux, arm64]'}
        names = splits | builds | verifies | {'joined', 'single 1/1'}
        assert set(graph) == names, graph
        assert graph['joined'] == ['test', 'joined', 'dag', sorted(splits | builds)], graph
        for name in verifies:
            assert graph[name] == ['test', 'verify', 'dag', ['build' + name[6:]]], graph
        for group, variants in [('split', splits), ('build', builds)]:
            assert all(graph[name] == ['build', group, 'stage', []] for name in variants), graph

        def finish(expected):
            run_job(root, env, base, token, project['id'], 'main', runner_tag, runner,
                    expected, trace_marker=b'parallel:', pipeline_source='api', settle_timeout=35)
            wait_for(lambda: call(path)['status'] == 'success', 'pipeline never reached success')

        finish(names)
        jobs = {job['name']: job['id'] for job in call(path + '/jobs?per_page=100')}

        def marker(job_id):
            code, trace = smoke.api(base, '/api/v4' + scope + f'/jobs/{job_id}/trace', 'Bearer ' + token)
            assert code == 200
            clean = re.sub(r'\x1b\[[0-9;]*[A-Za-z]', '', trace.decode())
            lines = re.findall(r'parallel:[a-z0-9_-]+:[a-z0-9_-]+:[0-9]+(?::[a-z0-9_-]+){0,2}', clean)
            assert len(lines) == 1, (job_id, lines, clean.count('parallel:'))
            return lines[0]

        markers = {name: marker(job_id) for name, job_id in jobs.items()}
        assert markers['joined'] == 'parallel:joined:unset:1', markers
        assert markers['single 1/1'] == 'parallel:single:1:1', markers
        assert markers['verify: [linux, arm64]'] == 'parallel:verify:2:3:linux:arm64', markers
        last = 'build: [macos, arm64]'
        assert markers[last] == 'parallel:build:3:3:macos:arm64', markers
        retry = call(f"/jobs/{jobs[last]}/retry", 'POST', expected=201)
        assert retry['id'] != jobs[last]
        run_job(root, env, base, token, project['id'], 'main', runner_tag, runner,
                names, trace_marker=b'parallel:', pipeline_source='api', settle_timeout=35)
        assert marker(retry['id']) == markers[last]
        return {'upstream': PIN, 'git_commit': sha, 'graph': graph, 'runner_variables': markers, 'retry': True}
    finally:
        call('', 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ce', type=Path, help='Private CE owner credentials')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    document = git(args.upstream, 'show', 'HEAD:' + str(DOCUMENT))
    credentials = json.loads(args.ce.read_text().splitlines()[-1])['owner'] if args.ce else None
    if credentials:
        os.environ.update(QA_USERNAME=credentials['username'], QA_TOKEN=credentials['token'])
    with disposable_server(credentials and credentials['base'], prefix='ci-parallel-') as (
            root, env, base, actor, token):
        result = exercise(root, env, base, actor, token, document, args.runner)
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
