"""Check real pipeline sources and job environments on Forge or pinned GitLab CE."""

import argparse
from contextlib import ExitStack
import hashlib
import json
from pathlib import Path
import re
from urllib.parse import urlencode, urlsplit
from urllib.request import Request, urlopen
from uuid import uuid4

import gitlab
from playwright.sync_api import sync_playwright

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, disposable_server, git, smoke


RUNNER_TAG = 'forge-source-matrix-fixture'
RELEASE = 'fixture/annotated'
CONFIG = f'''\
stages: [compile]
inspect:
  stage: compile
  tags: [{RUNNER_TAG}]
  script:
    - test "$(git rev-parse HEAD)" = "$CI_COMMIT_SHA"
    - |
      printf 'source-case|%s|%s|%s|%s|%s|%s|%s\\n' "$CI_PIPELINE_SOURCE" "$CI_COMMIT_SHA" \\
        "$CI_COMMIT_REF_NAME" "${{CI_COMMIT_TAG:-}}" "${{QA_SOURCE_MARKER:-}}" \\
        "${{CI_PIPELINE_TRIGGERED:-}}" "$GITLAB_USER_LOGIN"
'''


def browser_pipeline(base, user, env, project, stock):
    if stock:
        login_password = env['QA_PASSWORD']
    else:
        from work_item_session import password

        login_password = password(env, user)
    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=env.get('CHROMIUM'))
        try:
            page = browser.new_page(locale='en-US', service_workers='block')
            origin = urlsplit(base)

            def same_origin(route):
                requested = urlsplit(route.request.url)
                if (requested.scheme, requested.netloc) == (origin.scheme, origin.netloc):
                    route.continue_()
                else:
                    route.abort()

            page.context.route('**/*', same_origin)
            page.goto(base + '/users/sign_in')
            page.locator('[name="user[login]"]').fill(user)
            page.locator('[name="user[password]"]').fill(login_password)
            page.locator('[name="user[password]"]').press('Enter')
            page.wait_for_url(lambda url: urlsplit(url).path != '/users/sign_in')
            pipelines = f"{base}/{project['path_with_namespace']}/-/pipelines"
            assert page.goto(pipelines + '/new?ref=main').ok
            page.get_by_test_id('run-pipeline-button').click()
            page.wait_for_url(re.compile(re.escape(pipelines) + r'/\d+$'))
            return int(urlsplit(page.url).path.rsplit('/', 1)[-1])
        finally:
            browser.close()


def exercise(root, env, base, user, token, runner, stock):
    def call(path, method='GET', payload=None, expected=200):
        code, result = api(base, token, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    if stock:
        release = call('/version')
        assert (release['version'], release['revision']) == ('19.6.2', PIN[:11])
        instance = {'upstream': PIN}
    else:
        with Path(smoke.BINARY).open('rb') as binary:
            instance = {'forge_binary_sha256': hashlib.file_digest(binary, 'sha256').hexdigest()}

    work = root / 'source'
    smoke.git(env, 'init', '-b', 'main', work)
    (work / '.gitlab-ci.yml').write_text(CONFIG)
    identity = env | {'GIT_AUTHOR_DATE': '2026-01-15T12:00:00Z', 'GIT_COMMITTER_DATE': '2026-01-15T12:00:00Z'}
    smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
    smoke.git(identity, '-c', 'user.name=Pipeline source QA', '-c', 'user.email=qa@example.invalid',
              'commit', '-m', 'Shared source probe', cwd=work)
    sha = git(work, 'rev-parse', 'HEAD')
    smoke.git(identity, '-c', 'user.name=Pipeline source QA', '-c', 'user.email=qa@example.invalid',
              'tag', '-a', RELEASE, '-m', 'Annotated source probe', cwd=work)
    assert git(work, 'rev-parse', RELEASE) != sha

    cases = {}
    with ExitStack() as cleanup:
        project = call('/projects', 'POST', {
            'name': 'source-proof-' + uuid4().hex[:8], 'visibility': 'private', 'default_branch': 'main',
            'auto_devops_enabled': False, 'ci_pipeline_variables_minimum_override_role': 'maintainer',
        }, 201)
        scope = f"/projects/{project['id']}"
        cleanup.callback(call, scope, 'DELETE', expected=202)
        remote = f"{base}/{project['path_with_namespace']}.git"

        def push(refspec):
            smoke.git(env, 'push', remote, refspec, cwd=work, credentials=smoke.auth(user, token))

        def find(ref, source):
            query = urlencode({'ref': ref, 'source': source, 'sha': sha})
            rows = wait_for(lambda: call(scope + '/pipelines?' + query), f'{source} pipeline for {ref} missing')
            row, = rows
            return row['id']

        def verify(case, pipeline, source, ref, variable='', tag='', triggered=''):
            route = f'{scope}/pipelines/{pipeline}'
            row = call(route)
            assert (row['sha'], row['source'], row['ref'], row['tag']) == (sha, source, ref, bool(tag)), case
            assert row['status'] != 'failed', (case, row.get('config_error'))

            def queued():
                jobs = call(route + '/jobs')
                return [(job['name'], job['stage'], job['status'], job['allow_failure']) for job in jobs] == [
                    ('inspect', 'compile', 'pending', False),
                ]

            wait_for(queued, f'{case} did not queue its expected job')
            marker = '|'.join(['source-case', source, sha, ref, tag, variable, triggered, user]).encode()
            assert run_job(root, env, base, token, project['id'], ref, RUNNER_TAG, runner, {'inspect'},
                           trace_marker=marker, pipeline_source=source, settle_timeout=30)
            wait_for(lambda: call(route)['status'] == 'success', f'{case} did not complete successfully')
            cases[case] = {'sha': sha, 'source': source, 'ref': ref, 'tag': bool(tag), 'job': 'inspect',
                           'queued': 'pending', 'final': 'success', 'runtime_marker': True}

        push('HEAD:refs/heads/main')
        verify('git_branch', find('main', 'push'), 'push', 'main')
        push(f'refs/tags/{RELEASE}')
        verify('git_tag', find(RELEASE, 'push'), 'push', RELEASE, tag=RELEASE)

        body = {'ref': 'main', 'variables': [{'key': 'QA_SOURCE_MARKER', 'value': 'rest'}]}
        rest = call(scope + '/pipeline', 'POST', body, 201)
        verify('rest_api', rest['id'], 'api', 'main', variable='rest')
        with gitlab.Gitlab(base, private_token=token, timeout=30) as client:
            sdk_project = client.projects.get(project['id'])
            body['variables'][0]['value'] = 'sdk'
            verify('python_gitlab', sdk_project.pipelines.create(body).id, 'api', 'main', variable='sdk')

        verify('browser_run_pipeline', browser_pipeline(base, user, env, project, stock), 'web', 'main')

        trigger = call(scope + '/triggers', 'POST', {'description': 'Disposable trigger'}, 201)
        cleanup.callback(call, scope + f"/triggers/{trigger['id']}", 'DELETE', expected=204)
        request = Request(base + '/api/v4' + scope + '/trigger/pipeline', method='POST',
                          headers={'Content-Type': 'application/x-www-form-urlencoded'},
                          data=urlencode({'token': trigger['token'], 'ref': 'main',
                                          'variables[QA_SOURCE_MARKER]': 'trigger'}).encode())
        with urlopen(request, timeout=25) as response:
            assert response.status == 201
            triggered = json.load(response)
        verify('external_trigger_token', triggered['id'], 'trigger', 'main', 'trigger', triggered='true')

        schedule = call(scope + '/pipeline_schedules', 'POST', {'description': 'Disposable schedule', 'ref': 'main',
            'cron': '0 9 1 1 *', 'cron_timezone': 'UTC'}, 201)
        schedule_route = scope + f"/pipeline_schedules/{schedule['id']}"
        cleanup.callback(call, schedule_route, 'DELETE', expected=204)
        call(schedule_route + '/variables', 'POST', {'key': 'QA_SOURCE_MARKER', 'value': 'schedule'}, 201)
        call(schedule_route + '/play', 'POST', expected=201)
        verify('schedule_play', find('main', 'schedule'), 'schedule', 'main', 'schedule')

    return {'instance': instance, 'head': sha, 'python_gitlab': gitlab.__version__, 'cases': cases}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable local CE with QA_USERNAME, QA_TOKEN and QA_PASSWORD')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-sources-') as (root, env, base, user, token):
        report = exercise(root, env, base, user, token, args.runner.resolve(), bool(args.base))
    args.output.write_text(json.dumps(report, indent=2, sort_keys=True) + '\n')
    print('PASS: seven pipeline launch routes and official Runner source, SHA and variables')
