"""Verify that an automatic delayed job rechecks its author's current permissions."""

import argparse
from datetime import datetime
import json
import os
from pathlib import Path
import time
from uuid import uuid4

from ci_delayed_jobs import QUERY
from ci_deployments import wait_for
from run import PIN, api, disposable_server, smoke


def verify(base, owner, developer):
    def call(token, path, method='GET', payload=None, expected=200):
        code, result = api(base, token, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    user = call(developer, '/user')
    project = call(owner, '/projects', 'POST', {
        'name': 'delayed-access-' + uuid4().hex[:8], 'initialize_with_readme': True,
        'visibility': 'private', 'default_branch': 'main', 'auto_devops_enabled': False,
    }, 201)
    scope = f'/projects/{project["id"]}'
    member = scope + f'/members/{user["id"]}'

    def grant():
        call(owner, scope + '/members', 'POST', {'user_id': user['id'], 'access_level': 30}, 201)

    try:
        grant()
        ci = '''workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
    - when: never
later: {script: echo fixture, when: delayed, start_in: 7 seconds}
'''
        call(owner, scope + '/repository/commits', 'POST', {
            'branch': 'unprotected', 'start_branch': 'main', 'commit_message': 'Schedule a synthetic job',
            'actions': [{'action': 'create', 'file_path': '.gitlab-ci.yml', 'content': ci}],
        }, 201)
        pipeline = call(developer, scope + '/pipeline', 'POST', {'ref': 'unprotected'}, 201)

        def job():
            rows = call(owner, scope + f'/pipelines/{pipeline["id"]}/jobs')
            return rows[0] if rows else None

        def graph_job():
            status, raw = smoke.api(base, '/api/graphql', 'Bearer ' + owner, 'POST', {
                'query': QUERY, 'variables': {'path': project['path_with_namespace'], 'iid': str(pipeline['iid'])},
            })
            data = json.loads(raw)
            assert status == 200 and not data.get('errors'), data.get('errors')
            return data['data']['project']['pipeline']['jobs']['nodes'][0]

        wait_for(lambda: (row := job()) and row['status'] == 'scheduled', 'the Developer timer was not scheduled')
        timer = graph_job()['scheduledAt']
        due = datetime.fromisoformat(timer).timestamp()
        call(owner, member, 'DELETE', expected=204)
        assert time.time() < due, 'the fixture removed the role after the deadline'
        time.sleep(max(due + 8 - time.time(), 0))
        assert job()['status'] == 'scheduled' and graph_job()['scheduledAt'] == timer
        grant()
        wait_for(lambda: job()['status'] == 'pending', 'the restored Developer did not enqueue on retry', timeout=65)
        return {'revoked_at_due': 'scheduled', 'retained_original_deadline': True,
                'regranted_before_retry': 'pending'}
    finally:
        call(owner, scope, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    with disposable_server(args.base, prefix='ci-delay-acl-') as (_, env, base, _, owner):
        developer = (os.environ['QA_DEVELOPER_TOKEN'] if args.base else
                     smoke.run(smoke.BINARY, 'create-user', 'developer', env=env).stdout.decode().strip())
        result = verify(base, owner, developer)
    args.output.write_text(json.dumps({'upstream': PIN, 'results': result}, indent=2) + '\n')
