"""Run the original CE conditional inputs form and its unchanged GraphQL requests."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import sys
import tempfile
from urllib.parse import urlsplit
from urllib.request import Request, urlopen
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_native_branch import ce_browser
from ce_schedule_browser import operation

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'compat'))
from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, smoke

OPERATIONS = {'ciPipelineCreationInputs', 'internalPipelineCreate'}
MARKER = b'conditional-inputs-browser-verified'
MUTATION = Path('app/assets/javascripts/ci/pipeline_new/graphql/mutations/create_pipeline.mutation.graphql')


@contextmanager
def project(root, env, base, owner, label):
    def call(path, method='GET', data=None, expected=200):
        status, result = api(base, owner['token'], path, method, data)
        assert status == expected, (path, status, result)
        return result

    row = call('/projects', 'POST', {'name': label, 'visibility': 'private',
                                    'auto_devops_enabled': False, 'default_branch': 'main'}, 201)
    scope = f"/projects/{row['id']}"
    path = row['path_with_namespace']
    try:
        work = root / 'client'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(f"""\
spec:
  inputs:
    environment:
      options: [development, production]
      default: development
    size:
      rules:
        - if: $[[ inputs.environment ]] == 'production'
          options: [large, xlarge]
          default: large
        - options: [small, medium]
          default: small
---
workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "web"'
check:
  tags: ['{label}']
  script:
    - 'test "$CI_PIPELINE_SOURCE" = web'
    - 'test "$[[ inputs.environment ]]" = production'
    - 'test "$[[ inputs.size ]]" = xlarge'
    - echo {MARKER.decode()}
""")
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        commit_env = env | dict.fromkeys(('GIT_AUTHOR_DATE', 'GIT_COMMITTER_DATE'), '2026-11-27T00:00:00Z')
        smoke.git(commit_env, '-c', 'user.name=Conditional CI Browser QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Add conditional inputs', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + path + '.git', 'HEAD:refs/heads/main', cwd=work,
                  credentials=smoke.auth(owner['username'], owner['token']))
        wait_for(lambda: api(base, owner['token'], scope + '/repository/branches/main')[0] == 200,
                 'test branch did not become visible')
        yield {'base': base, 'path': path, 'scope': scope, 'call': call, 'owner': owner,
               'id': row['id'], 'tag': label, 'sha': sha}
    finally:
        call(scope, 'DELETE', expected=202)


@contextmanager
def forge(root, env, username):
    with smoke.cluster(root, env) as database:
        env['DATABASE_URL'] = database
        token = smoke.run(smoke.BINARY, 'create-user', username, env=env).stdout.decode().strip()
        with smoke.application(root, env) as base:
            yield base, {'username': username, 'token': token}


def reject_unavailable_option(fixture, mutation):
    url = fixture['base'] + '/api/graphql'
    body = json.dumps({'query': mutation, 'operationName': 'internalPipelineCreate', 'variables': {
        'input': {'projectPath': fixture['path'], 'ref': 'main', 'inputs': [
            {'name': 'environment', 'value': 'production'}, {'name': 'size', 'value': 'small'},
        ]},
    }}).encode()
    request = Request(url, data=body, method='POST', headers={
        'Authorization': 'Bearer ' + fixture['owner']['token'], 'Content-Type': 'application/json',
    })
    with urlopen(request, timeout=25) as response:
        assert response.status == 200
        result = json.load(response)
    assert not result.get('errors'), result
    payload = result['data']['pipelineCreate']
    assert payload['pipeline'] is None and any('list of allowed options' in message
                                                for message in payload['errors']), payload
    assert fixture['call'](fixture['scope'] + '/pipelines?source=web') == []


def mount_rust_graphql(context, origin, fixture, forwarded):
    def dispatch(route):
        name = operation(route.request)
        if name not in OPERATIONS:
            route.fallback()
            return
        payload = route.request.post_data_json
        variables = payload['variables'].get('input', payload['variables'])
        assert variables.get('projectPath', variables.get('fullPath')) == fixture['path']
        request = Request(fixture['base'] + '/api/graphql', method='POST',
                          data=route.request.post_data_buffer, headers={
                              'PRIVATE-TOKEN': fixture['owner']['token'],
                              'Content-Type': 'application/json',
                          })
        with urlopen(request, timeout=30) as response:
            assert response.headers['Cache-Control'] == 'no-store'
            forwarded.add(name)
            route.fulfill(status=response.status, body=response.read(), content_type='application/json')

    context.route(origin + '/api/graphql', dispatch)
    # The Rust pipeline ID belongs to the disposable Forge database.
    context.route(re.compile(re.escape(origin + '/' + fixture['path'] + '/-/pipelines/') + r'[0-9]+$'),
                  lambda route: route.fulfill(status=204) if route.request.is_navigation_request()
                  else route.fallback())


def browser_flow(browser, root, env, stock, fixture, runner, rust):
    origin = stock['base']
    context = ce_browser.browser_context(browser, origin, 'desktop')
    forwarded = set()
    if rust:
        mount_rust_graphql(context, origin, fixture, forwarded)
    page = context.new_page()
    call = fixture['call']
    url = origin + '/' + fixture['path'] + '/-/pipelines/new'

    def dropdown(name):
        return page.get_by_test_id('input-row').filter(
            has=page.get_by_text(name, exact=True)).get_by_test_id('base-dropdown-toggle')

    def set_value(name, value):
        dropdown(name).click()
        page.get_by_role('option', name=value, exact=True).click()

    try:
        ce_browser.sign_in(page, stock, origin, proxied=False)
        with page.expect_response(lambda response: operation(response.request) == 'ciPipelineCreationInputs',
                                  timeout=30000):
            assert page.goto(url, wait_until='domcontentloaded').ok
        expect(dropdown('environment')).to_have_text('development', timeout=30000)
        expect(dropdown('size')).to_have_text('small')
        set_value('environment', 'production')
        expect(dropdown('size')).to_have_text('large')
        dropdown('size').click()
        expect(page.get_by_role('option', name='small', exact=True)).to_have_count(0)
        page.get_by_role('option', name='xlarge', exact=True).click()

        destination = '/' + fixture['path'] + '/-/pipelines/'
        with page.expect_request(lambda request: request.is_navigation_request()
                                 and urlsplit(request.url).path.startswith(destination)) as visited:
            with page.expect_response(lambda response: operation(response.request) == 'internalPipelineCreate',
                                      timeout=30000) as submitted:
                page.get_by_test_id('run-pipeline-button').click()
            response = submitted.value
            assert response.status == 200
        mutation = response.request.post_data_json['variables']['input']
        actual_inputs = {entry['name']: entry['value'] for entry in mutation['inputs']}
        assert actual_inputs == {'environment': 'production', 'size': 'xlarge'}, mutation
        assert mutation['ref'] == 'main'
        collection = fixture['scope'] + '/pipelines'
        rows = wait_for(lambda: call(collection + '?source=web'), 'created web pipeline')
        assert len(rows) == 1 and rows[0]['sha'] == fixture['sha'] and rows[0]['ref'] == 'main', rows
        assert urlsplit(visited.value.url).path == destination + str(rows[0]['id'])
        run_job(root, env, fixture['base'], fixture['owner']['token'], fixture['id'], 'main',
                fixture['tag'], runner, {'check'}, trace_marker=MARKER, pipeline_source='web')
        path = collection + f"/{rows[0]['id']}"
        wait_for(lambda: call(path)['status'] == 'success', 'completed browser pipeline')
    finally:
        context.close()
    if rust:
        assert forwarded == OPERATIONS, forwarded
    return {'original_form_initial_defaults': ['development', 'small'],
            'selecting_production_changes_size_default_and_options': True,
            'submitted_inputs': actual_inputs, 'pipeline_source': 'web',
            'navigates_to_pipeline_path': True, 'runner_completed_job': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ce', type=Path, required=True, help='Private CE credential JSON')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--stock-only', action='store_true')
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert git(args.upstream, 'diff', 'HEAD', '--', str(MUTATION)) == ''
    mutation = (args.upstream / MUTATION).read_text()
    stock = json.loads(args.ce.read_text().splitlines()[-1])
    stock['base'] = stock['base'].rstrip('/')
    assert urlsplit(stock['base']).hostname == '127.0.0.1'
    label = 'conditional-submit-' + uuid4().hex[:8]
    ce_env, forge_env = os.environ.copy(), os.environ.copy()
    with tempfile.TemporaryDirectory() as temporary, sync_playwright() as playwright:
        root = Path(temporary)
        ce_root, forge_root = root / 'ce', root / 'forge'
        ce_root.mkdir()
        forge_root.mkdir()
        with (
            playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser,
            project(ce_root, ce_env, stock['base'], stock, label) as stock_project,
        ):
            reject_unavailable_option(stock_project, mutation)
            result = browser_flow(browser, ce_root, ce_env, stock, stock_project, args.runner, False)
            if not args.stock_only:
                with forge(forge_root, forge_env, stock['username']) as (base, actor), \
                     project(forge_root, forge_env, base, actor, label) as rust_project:
                    assert stock_project['sha'] == rust_project['sha']
                    reject_unavailable_option(rust_project, mutation)
                    assert result == browser_flow(browser, forge_root, forge_env, stock, rust_project,
                                                  args.runner, True)
    result['graphql_rejects_inactive_option_without_pipeline'] = True
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
