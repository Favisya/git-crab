"""Exercise the stock bulk manual action with disposable owner and Reporter sessions."""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
from secrets import token_urlsafe
import subprocess
from tempfile import TemporaryDirectory
from urllib.parse import quote
from uuid import uuid4

from playwright.sync_api import sync_playwright

from ci_deployments import wait_for
from run import PIN, api, smoke


STAGE = 'review qa'
CONFIG = '''stages: ["review qa", "scheduled only", next]
required: {script: echo fixture, stage: "review qa", when: manual, allow_failure: false}
optional: {script: echo fixture, stage: "review qa", when: manual, allow_failure: true}
regular_timer: {script: echo fixture, stage: "review qa", when: delayed, start_in: 20 minutes}
independent_timer: {script: echo fixture, stage: "scheduled only", needs: [], when: delayed, start_in: 20 minutes}
other: {script: echo fixture, stage: next, needs: [], when: manual, allow_failure: false}
'''
GRAPH = '''query($path:ID!,$iid:ID!){project(fullPath:$path){pipeline(iid:$iid){
  stages{nodes{name detailedStatus{group action{title icon path}}}}
}}}'''


@contextmanager
def accounts(base):
    if base:
        names = ('QA_USERNAME', 'QA_PASSWORD', 'QA_TOKEN')
        owner = tuple(os.environ[name] for name in names)
        reporter = tuple(os.environ[name.replace('QA_', 'QA_REPORTER_')] for name in names)
        yield base.rstrip('/'), owner, reporter
        return
    with TemporaryDirectory(prefix='ci-stage-') as name:
        root = Path(name)
        env = os.environ.copy()
        with smoke.cluster(root, env) as dsn:
            env['DATABASE_URL'] = dsn
            people = []
            for user in ('owner', 'reporter'):
                token = smoke.run(smoke.BINARY, 'create-user', user, env=env).stdout.decode().strip()
                password = token_urlsafe(27)
                subprocess.run([smoke.BINARY, 'set-password', user], env=env, input=(password+'\n').encode(), check=True)
                people.append((user, password, token))
            with smoke.application(root, env) as url:
                yield url, *people


def browser_session(browser, base, person):
    ctx = browser.new_context()

    def local(route):
        if route.request.url.startswith(base + '/'):
            route.continue_()
        else:
            route.abort()

    ctx.route('**/*', local)
    page = ctx.new_page()
    page.goto(base + '/users/sign_in', wait_until='domcontentloaded')
    page.locator('[name="user[login]"]').fill(person[0])
    page.locator('[name="user[password]"]').fill(person[1])
    page.get_by_test_id('sign-in-button').click()
    page.wait_for_url(lambda url: '/users/sign_in' not in url)
    page.wait_for_load_state('domcontentloaded')
    headers = {'Accept': 'application/json', 'Origin': base, 'X-Requested-With': 'XMLHttpRequest'}
    csrf = page.locator('meta[name="csrf-token"]')
    if csrf.count():
        headers['X-CSRF-Token'] = csrf.get_attribute('content')
    page.close()
    return ctx, headers


def verify(base, owner, reporter, mirror_status):
    def rest(path, method='GET', payload=None, expected=200):
        code, result = api(base, owner[2], path, method, payload)
        expected = (expected,) if isinstance(expected, int) else expected
        assert code in expected, (method, path, code, expected)
        return result

    project = rest('/projects', 'POST', {
        'name': 'stage-play-' + uuid4().hex[:8], 'initialize_with_readme': True,
        'visibility': 'private', 'default_branch': 'main', 'auto_devops_enabled': False,
    }, 201)
    scope = f'/projects/{project["id"]}'
    project_path = project['path_with_namespace']

    def create(branch, config=CONFIG, child=None):
        actions = [{'action': 'create', 'file_path': '.gitlab-ci.yml', 'content': config}]
        if child:
            actions.append({'action': 'create', 'file_path': 'child.yml', 'content': child})
        commit = rest(scope + '/repository/commits', 'POST', {
            'branch': branch, 'start_branch': 'main', 'commit_message': 'Manual stage fixture',
            'actions': actions,
        }, 201)
        return wait_for(lambda: rest(scope + '/pipelines?sha=' + commit['id']), 'no push pipeline')[0]

    def states(pipeline):
        return {job['name']: job['status'] for job in rest(scope + f'/pipelines/{pipeline["id"]}/jobs')}

    def stages(pipeline, person):
        status, raw = smoke.api(base, '/api/graphql', 'Bearer ' + person[2], 'POST', {
            'query': GRAPH, 'variables': {'path': project_path, 'iid': str(pipeline['iid'])},
        })
        result = json.loads(raw)
        assert status == 200 and not result.get('errors'), result.get('errors')
        return {row['name']: row['detailedStatus'] for row in result['data']['project']['pipeline']['stages']['nodes']}

    try:
        status, person = api(base, reporter[2], '/user')
        assert status == 200 and person['username'] == reporter[0]
        rest(scope + '/members', 'POST', {'user_id': person['id'], 'access_level': 20}, 201)
        pipeline = create('play-stage')
        initial = {'required': 'manual', 'optional': 'manual', 'regular_timer': 'scheduled',
                   'independent_timer': 'scheduled', 'other': 'manual'}
        wait_for(lambda: states(pipeline) == initial, 'the staged jobs did not reach their starting states')
        for person in (owner, reporter):
            projections = stages(pipeline, person)
            for name, group in ((STAGE, 'manual'), ('scheduled only', 'scheduled')):
                probe = projections[name]
                action = probe['action']
                assert probe['group'] == group and action['title'] == 'Run all manual' and action['icon'] == 'play', probe
                assert action['path'].endswith('/stages/' + quote(name, safe='') + '/play_manual'), action

        with sync_playwright() as driver:
            browser = driver.chromium.launch(executable_path=os.environ.get('CHROMIUM') or '/usr/bin/chromium')
            owned, owner_headers = browser_session(browser, base, owner)
            read_only, reporter_headers = browser_session(browser, base, reporter)

            def post(client, headers, pipe, name):
                suffix = quote(name, safe='')
                path = f'/{project_path}/-/pipelines/{pipe["id"]}/stages/{suffix}/play_manual'
                return client.request.post(base + path, headers=headers, max_redirects=0).status

            assert post(read_only, reporter_headers, pipeline, STAGE) == 404
            assert post(owned, owner_headers, pipeline, 'missing stage') == 404
            assert post(owned, owner_headers, pipeline, 'scheduled only') == 204
            assert states(pipeline) == initial
            assert post(owned, owner_headers, pipeline, STAGE) == 204
            after = initial | {'required': 'pending', 'optional': 'pending'}
            wait_for(lambda: states(pipeline) == after, 'bulk play did not enqueue only the two manual jobs')
            assert post(owned, owner_headers, pipeline, STAGE) == 204
            target = create('archive-stage')
            wait_for(lambda: states(target) == initial, 'the archival fixture did not settle')
            rest(scope + '/archive', 'POST', expected=(200, 201))
            try:
                assert post(owned, owner_headers, target, STAGE) == 404
                assert states(target) == initial
            finally:
                rest(scope + '/unarchive', 'POST', expected=(200, 201))

            mirror = create('mirror-stage', '''work: {script: echo fixture, when: manual, allow_failure: false}
mirror: {trigger: {include: child.yml, strategy: mirror}, when: manual, allow_failure: false}
''', 'child: {script: echo fixture, when: manual, allow_failure: false}\n')

            def bridge():
                rows = rest(scope + f'/pipelines/{mirror["id"]}/bridges')
                return rows[0] if rows else None

            item = wait_for(lambda: row if (row := bridge()) and row['status'] == 'manual' else None,
                            'no manual bridge for the stage fixture')
            assert item.get('downstream_pipeline') is None
            rest(scope + f'/jobs/{item["id"]}/play', 'POST')
            linked = wait_for(lambda: row if (row := bridge()) and row['status'] == 'manual'
                              and row.get('downstream_pipeline') else None, 'no linked manual child')
            assert states(mirror) == {'work': 'manual'}
            assert post(owned, owner_headers, mirror, 'test') == 204
            wait_for(lambda: states(mirror) == {'work': 'pending'}, 'ordinary manual job was not queued')
            wait_for(lambda: bridge()['status'] == mirror_status, 'unexpected linked bridge status after bulk play')
            assert post(owned, owner_headers, mirror, 'test') == 204
            current = bridge()
            assert current['id'] == linked['id'] and current['status'] == mirror_status
            assert current['downstream_pipeline']['id'] == linked['downstream_pipeline']['id']
            assert current['downstream_pipeline']['status'] == 'manual'
            browser.close()
    finally:
        rest(scope, 'DELETE', expected=202)
    return {'initial': initial, 'after': after, 'owner': 204, 'reporter': 404, 'archived_owner': 404,
            'repeat': 204, 'unknown_stage': 404, 'scheduled_only': 204, 'stage_actions': True,
            'linked_mirror': {'bridge_status': mirror_status, 'child_id_preserved': True, 'child_status': 'manual'}}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    with accounts(args.base) as (base, owner, reporter):
        # CE enqueues the linked bridge again. Its child stays blocked under the original ID.
        result = verify(base, owner, reporter, 'pending' if args.base else 'manual')
    args.output.write_text(json.dumps({'upstream': PIN, 'results': result}, indent=2) + '\n')
