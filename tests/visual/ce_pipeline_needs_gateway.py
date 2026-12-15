"""Compare the original CE dependency graph with its bound Forge query through the gateway."""
import argparse
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_conditional_pipeline_browser import ce_browser, forge, git, PIN, smoke
from ce_pipeline_inputs_gateway import request_preview
from ci_deployments import wait_for
from ci_pipeline_needs_graphql import DOCUMENT, MARKER, fixture, graph
from ci_rules import run_job

OPERATION = 'getPipelineNeeds'
JOBS = {'assemble', 'independent', 'verify'}


def operation(request):
    if request.method == 'POST' and urlsplit(request.url).path == '/api/graphql':
        body = request.post_data_json
        if isinstance(body, dict) and body.get('operationName') == OPERATION:
            return body
    return None


def graph_view(browser, ce, project, pipeline, port=None, routed=False):
    origin = ce['base']
    context = ce_browser.browser_context(browser, origin, 'desktop', port)
    try:
        page = context.new_page()
        ce_browser.sign_in(page, ce, origin, proxied=port is not None)
        path = f"/{project['path_with_namespace']}/-/pipelines/{pipeline['id']}"
        response = page.goto(origin + path, wait_until='domcontentloaded')
        assert response.ok and urlsplit(page.url).path == path
        if port:
            assert response.headers.get('x-forge-web') == 'gitlab-ce'

        layer = page.get_by_role('button', name='Job dependencies', exact=True)
        expect(layer).to_be_visible(timeout=30000)
        with page.expect_response(lambda response: operation(response.request) is not None,
                                  timeout=30000) as needs:
            layer.click()
        reply = needs.value
        request = reply.request
        body = operation(request)
        assert body['variables'] == {'projectPath': project['path_with_namespace'], 'iid': str(pipeline['iid'])}
        expected_route = 'forge-pipeline-needs' if routed else ('gitlab-ce' if port else None)
        assert reply.status == 200 and reply.headers.get('x-forge-web') == expected_route
        if routed:
            assert reply.headers.get('cache-control') == 'no-store'
        requested_headers = request.all_headers()
        assert 'x-csrf-token' in requested_headers and 'cookie' in requested_headers
        result = reply.json()
        assert not result.get('errors'), result
        selected = result['data']['project']
        assert selected['id'] == f"gid://gitlab/Project/{project['id']}"
        assert selected['pipeline']['id'] == f"gid://gitlab/Ci::Pipeline/{pipeline['id']}"
        stages, _ = graph(selected['pipeline'])

        toggle = page.get_by_role('switch', name='Show dependencies')
        expect(toggle).to_be_visible(timeout=30000)
        toggle.click()
        links = page.locator('#link-svg path[d]')
        expect(links).to_have_count(1, timeout=30000)

        rows = page.locator('[data-testid="ci-job-item"]:visible').get_by_test_id('job-name-row')
        expect(rows).to_have_count(3)
        names = {row.locator('div[title]').first.get_attribute('title') for row in rows.all()}
        assert names == JOBS, names
        return {'stages': stages, 'visible_jobs': sorted(names), 'dependency_links': links.count(),
                'transport': {'method': request.method, 'path': urlsplit(request.url).path,
                              'json_object': isinstance(body, dict), 'operation': OPERATION,
                              'iid_type': type(body['variables']['iid']).__name__,
                              'requested_typenames': '__typename' in body.get('query', ''),
                              'csrf_header': True, 'session_cookie': True}}
    finally:
        context.close()


def save_binding(path, config):
    with os.fdopen(os.open(path, os.O_CREAT | os.O_TRUNC | os.O_WRONLY, 0o600), 'w') as file:
        json.dump(config, file)


def completed(root, env, base, ce, label, project, scope, call, pipeline, runner):
    run_job(root, env, base, ce['token'], project['id'], 'main', label, runner, JOBS,
            trace_marker=MARKER, pipeline_source='api')
    wait_for(lambda: call(scope + f"/pipelines/{pipeline['id']}")['status'] == 'success',
             'pipeline aggregate did not reach success')


def check_denied(browser, gateway, binding, ce, project, pipeline, document, expected, signed_in):
    base = ce['base']
    with ce_browser.gateway(gateway, base, base, pipeline_inputs_binding=binding) as (port, _):
        context = ce_browser.browser_context(browser, base, 'desktop', port)
        try:
            page = context.new_page()
            if signed_in:
                ce_browser.sign_in(page, ce, base, proxied=True)
            else:
                assert page.goto(base + '/users/sign_in', wait_until='domcontentloaded').ok
            result = request_preview(page, {'query': document, 'operationName': OPERATION,
                                           'variables': {'projectPath': project['path_with_namespace'],
                                                         'iid': str(pipeline['iid'])}})
            assert result['status'] == expected and result['route'] is None, result
            assert 'data' not in result['body'] and result['body']['errors'], result
        finally:
            context.close()


def run(args, ce):
    assert urlsplit(ce['base']).hostname == '127.0.0.1'
    label = 'needs-gateway-' + uuid4().hex[:8]
    env = os.environ | dict.fromkeys(('GIT_AUTHOR_DATE', 'GIT_COMMITTER_DATE'), '2026-11-27T00:00:00Z')
    with tempfile.TemporaryDirectory() as directory, sync_playwright() as driver:
        root = Path(directory)
        stock_root, forge_root = root / 'ce', root / 'forge'
        stock_root.mkdir()
        forge_root.mkdir()
        with (driver.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser,
              fixture(stock_root, env, ce['base'], ce, label) as stock):
            if args.stock_only:
                completed(stock_root, env, ce['base'], ce, label, *stock, args.runner)
                return graph_view(browser, ce, stock[0], stock[3])
            with (forge(forge_root, env, ce['username']) as (base, actor),
                  fixture(forge_root, env, base, actor, label) as rust,
                  fixture(stock_root, env, ce['base'], ce, label + '-other') as other):
                return paired(args, browser, ce, root, env, stock, base, actor, rust, other, label)


def paired(args, browser, ce, root, env, stock, base, actor, rust, other, label):
    project, scope, call, first = stock
    rust_project, rust_scope, rust_call, rust_first = rust
    assert project['path_with_namespace'] == rust_project['path_with_namespace']
    assert first['sha'] == rust_first['sha']

    # Keep the same commit on both servers and vary one job using a real pipeline variable.
    client = root / 'ce' / label
    config = client / '.gitlab-ci.yml'
    with config.open('a') as file:
        file.write(f"""\
variant:
  stage: check
  rules:
    - if: '$GATEWAY_VARIANT == "different"'
  script: ['echo {MARKER.decode()}']
""")
    smoke.git(env, 'add', '.gitlab-ci.yml', cwd=client)
    smoke.git(env, '-c', 'user.name=Dependency Graph QA', '-c', 'user.email=qa@example.invalid',
              'commit', '-m', 'Dependency graph variants', cwd=client)
    sha = git(client, 'rev-parse', 'HEAD')
    for fixture_base, owner, row, prefix, api, previous in (
        (ce['base'], ce, project, scope, call, first), (base, actor, rust_project, rust_scope, rust_call, rust_first),
    ):
        api(prefix + f"/pipelines/{previous['id']}/cancel", 'POST')
        smoke.git(env, 'push', fixture_base + '/' + row['path_with_namespace'] + '.git',
                  'HEAD:refs/heads/main', cwd=client, credentials=smoke.auth(owner['username'], owner['token']))
        assert api(prefix + '/repository/branches/main')['commit']['id'] == sha

    ce_pipeline = call(scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
    variant = rust_call(rust_scope + '/pipeline', 'POST', {'ref': 'main', 'variables': [
        {'key': 'GATEWAY_VARIANT', 'value': 'different'},
    ]}, 201)
    rust_call(rust_scope + f"/pipelines/{variant['id']}/cancel", 'POST')
    forge_pipeline = rust_call(rust_scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
    assert ce_pipeline['sha'] == forge_pipeline['sha'] == variant['sha'] == sha
    assert ce_pipeline['iid'] != forge_pipeline['iid'] and ce_pipeline['id'] != forge_pipeline['id']
    completed(root / 'ce', env, ce['base'], ce, label, project, scope, call, ce_pipeline, args.runner)
    completed(root / 'forge', env, base, actor, label, rust_project, rust_scope, rust_call, forge_pipeline, args.runner)

    stock_graph = graph_view(browser, ce, project, ce_pipeline)
    binding = root / 'gateway-binding.json'
    settings = {'forge_origin': base, 'project_path': project['path_with_namespace'],
                'username': ce['username'], 'ce_user_id': ce['user_id'], 'ce_project_id': project['id'],
                'forge_project_id': rust_project['id'], 'forge_token': actor['token'],
                'needs': {'ce_iid': ce_pipeline['iid'], 'forge_iid': forge_pipeline['iid'],
                          'forge_pipeline_id': forge_pipeline['id'], 'forge_user_id': rust_call('/user')['id']}}
    save_binding(binding, settings)
    with ce_browser.gateway(args.gateway, ce['base'], ce['base'], pipeline_inputs_binding=binding) as (port, _):
        assert graph_view(browser, ce, project, ce_pipeline, port, routed=True) == stock_graph
        assert graph_view(browser, ce, project, first, port) == stock_graph
        assert graph_view(browser, ce, other[0], other[3], port) == stock_graph

    document = (args.upstream / DOCUMENT).read_text()
    check_denied(browser, args.gateway, binding, ce, project, ce_pipeline, document, 403, False)
    save_binding(binding, settings | {'needs': settings['needs'] | {
        'forge_iid': variant['iid'], 'forge_pipeline_id': variant['id'],
    }})
    check_denied(browser, args.gateway, binding, ce, project, ce_pipeline, document, 409, True)
    return stock_graph | {'configured_graph_routed_to_forge': True, 'real_runner_jobs_per_backend': 3,
                          'unbound_iid_and_project_remain_on_ce': True,
                          'signed_out_denied_without_fallback': True,
                          'different_topology_for_same_commit_denied_without_fallback': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('ce', 'upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--gateway', type=Path)
    parser.add_argument('--stock-only', action='store_true')
    args = parser.parse_args()
    assert args.stock_only or args.gateway
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert git(args.upstream, 'diff', 'HEAD', '--', str(DOCUMENT)) == ''
    owner = json.loads(args.ce.read_text().splitlines()[-1])
    result = run(args, owner)
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
