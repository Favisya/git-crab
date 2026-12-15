"""Compare runner eligibility on the native Job Details JSON route."""

import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
from uuid import uuid4

from playwright.sync_api import sync_playwright

from ci_deployments import wait_for
from ci_stage_play import accounts, browser_session
from run import PIN, api, smoke


def exercise(base, owner, session, ce):
    def call(path, method='GET', payload=None, expected=200):
        code, result = api(base, owner[2], path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    observed = {}
    for label, runner_tags, level, contact, paused, expected in (
        ('no_runner', None, 'not_protected', False, False, (True, False, False)),
        ('wrong_tags', ['other'], 'not_protected', True, False, (True, False, True)),
        ('unprotected_ref', ['matching'], 'ref_protected', True, False, (True, False, True)),
        ('uncontacted_runner', ['matching'], 'not_protected', False, False, (True, False, True)),
        ('paused_runner', ['matching'], 'not_protected', True, True, (True, False, False)),
        ('online_eligible_runner', ['matching'], 'not_protected', True, False, (False, True, True)),
    ):
        with ExitStack() as cleanup:
            settings = {
                'name': 'job-stuck-' + uuid4().hex[:8], 'initialize_with_readme': True,
                'visibility': 'private', 'auto_devops_enabled': False,
            }
            if ce:
                settings['shared_runners_enabled'] = False
            project = call('/projects', 'POST', settings, 201)
            scope = f'/projects/{project["id"]}'
            cleanup.callback(call, scope, 'DELETE', expected=202)
            if runner_tags:
                runner = call('/user/runners', 'POST', {
                    'runner_type': 'project_type', 'project_id': project['id'], 'tag_list': runner_tags,
                    'run_untagged': False, 'access_level': level, 'paused': paused,
                }, 201)
                cleanup.callback(call, f'/runners/{runner["id"]}', 'DELETE', expected=204)
                if contact:
                    code, _ = smoke.api(base, '/api/v4/runners/verify', None, 'POST', {
                        'token': runner['token'], 'system_id': 'r_' + uuid4().hex[:12],
                        'info': {'version': '19.6.0', 'platform': 'linux', 'architecture': 'amd64'},
                    })
                    assert code == 200 and call(f'/runners/{runner["id"]}')['online'] is True, label

            commit = call(scope + '/repository/commits', 'POST', {
                'branch': 'unprotected', 'start_branch': project['default_branch'], 'commit_message': 'Jobs for runner matching',
                'actions': [{'action': 'create', 'file_path': '.gitlab-ci.yml', 'content': (
                    'pending: {script: echo fixture, tags: [matching]}\n'
                    'manual: {script: echo fixture, when: manual, allow_failure: false, tags: [matching]}\n'
                )}],
            }, 201)
            assert not call(scope + '/repository/branches/unprotected')['protected']
            pipeline = wait_for(lambda: call(scope + '/pipelines?sha=' + commit['id']), 'no push pipeline')[0]
            path = scope + f'/pipelines/{pipeline["id"]}/jobs'
            def queued():
                jobs = {job['name']: job for job in call(path)}
                statuses = {name: job['status'] for name, job in jobs.items()}
                return jobs if statuses == {'pending': 'pending', 'manual': 'manual'} else None

            jobs = wait_for(queued, f'jobs for {label} did not reach pending and manual')

            def details(job):
                root = base + '/' + project['path_with_namespace']
                response = session.request.get(root + f'/-/jobs/{job["id"]}.json', headers={'Accept': 'application/json'})
                assert response.status == 200, (label, job['name'], response.status)
                return response.json()

            pending, manual = (details(jobs[name]) for name in ('pending', 'manual'))
            state = (pending['stuck'], pending['runners'].get('online'), pending['runners'].get('available'))
            assert state == expected, (label, state, expected)
            assert manual['stuck'] is False, label
            observed[label] = {'stuck': state[0], 'online': state[1], 'available': state[2], 'manual_stuck': False}
    return observed


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    with accounts(args.base) as (base, owner, _), sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=os.environ.get('CHROMIUM') or '/usr/bin/chromium')
        session, _ = browser_session(browser, base, owner)
        result = exercise(base, owner, session, ce=args.base is not None)
        browser.close()
    args.output.write_text(json.dumps({'upstream': PIN, 'results': result}, indent=2) + '\n')
