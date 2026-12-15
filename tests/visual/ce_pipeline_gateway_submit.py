"""Run the original CE form through the gateway's explicit branch submit pilot."""
import argparse
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_conditional_pipeline_browser import MARKER, MUTATION, PIN, ce_browser, forge, git, project, smoke
from ce_pipeline_inputs_gateway import request_preview
from ce_schedule_browser import operation
from ci_deployments import wait_for
from ci_rules import run_job

BRANCH = 'pilot'


def save_binding(path, config):
    with os.fdopen(os.open(path, os.O_CREAT | os.O_TRUNC | os.O_WRONLY, 0o600), 'w') as file:
        json.dump(config, file)


def submit_payload(document, project_path, size):
    return {'query': document, 'operationName': 'internalPipelineCreate', 'variables': {'input': {
        'projectPath': project_path, 'ref': BRANCH, 'variables': [],
        'inputs': [{'name': 'environment', 'value': 'production'}, {'name': 'size', 'value': size}],
    }}}


def counts(stock, rust):
    return [len(fixture['call'](fixture['scope'] + '/pipelines?source=web')) for fixture in (stock, rust)]


def signed_in(browser, port, owner):
    context = ce_browser.browser_context(browser, owner['base'], 'desktop', port)
    page = context.new_page()
    try:
        ce_browser.sign_in(page, owner, owner['base'], proxied=True)
    except BaseException:
        context.close()
        raise
    return context, page


def check_rejected(browser, gateway, owner, binding, mutation, stock, rust, expected_counts):
    base = owner['base']
    with ce_browser.gateway(gateway, base, base, pipeline_inputs_binding=binding) as (port, _):
        context, page = signed_in(browser, port, owner)
        try:
            response = request_preview(page, mutation)
            assert response['status'] == 403 and response['route'] is None, response
            assert counts(stock, rust) == expected_counts
        finally:
            context.close()


def run_form(page, owner, fixture, rust):
    base = owner['base']
    form = base + '/' + fixture['path'] + '/-/pipelines/new?ref=' + BRANCH
    assert page.goto(form, wait_until='domcontentloaded').ok

    def dropdown(name):
        return page.get_by_test_id('input-row').filter(
            has=page.get_by_text(name, exact=True)).get_by_test_id('base-dropdown-toggle')

    expect(dropdown('size')).to_have_text('small', timeout=30000)
    dropdown('environment').click()
    page.get_by_role('option', name='production', exact=True).click()
    expect(dropdown('size')).to_have_text('large')
    dropdown('size').click()
    page.get_by_role('option', name='xlarge', exact=True).click()

    suffix = 'forge-pipelines' if rust else 'pipelines'
    prefix = '/' + fixture['path'] + f'/-/{suffix}/'
    with page.expect_response(lambda response: response.request.is_navigation_request()
                              and urlsplit(response.url).path.startswith(prefix), timeout=30000) as arrival:
        with page.expect_response(lambda response: operation(response.request) == 'internalPipelineCreate',
                                  timeout=30000) as submit:
            page.get_by_test_id('run-pipeline-button').click()
        expected = 'forge-pipeline-submit' if rust else 'gitlab-ce'
        assert submit.value.status == 200 and submit.value.headers['x-forge-web'] == expected
    mutation = submit.value.request.post_data_json['variables']['input']
    assert {item['name']: item['value'] for item in mutation['inputs']} == {'environment': 'production', 'size': 'xlarge'}
    assert mutation['ref'] == BRANCH

    [pipeline] = fixture['call'](fixture['scope'] + '/pipelines?source=web')
    assert pipeline['ref'] == BRANCH and pipeline['sha'] == fixture['sha'], pipeline
    assert arrival.value.status == 200 and urlsplit(arrival.value.url).path == prefix + str(pipeline['id'])
    if rust:
        assert arrival.value.headers['x-forge-web'] == 'forge-pipeline-status'
        assert arrival.value.headers['cache-control'] == 'no-store'
        status = arrival.value.json()
        assert status['project_id'] == fixture['id'] and status['id'] == pipeline['id']
        assert status['ref'] == BRANCH and status['sha'] == fixture['sha']
        assert status['user']['username'] == owner['username']
        assert 'web_url' not in status
    return arrival.value.url


def complete(root, env, fixture, runner):
    run_job(root, env, fixture['base'], fixture['owner']['token'], fixture['id'], BRANCH,
            fixture['tag'], runner, {'check'}, trace_marker=MARKER, pipeline_source='web')


def exercise(args, owner, root, ce_env, rust_env, stock, rust, document):
    binding = root / 'pilot.json'
    actor = rust['call']('/user')
    config = {'forge_origin': rust['base'], 'project_path': stock['path'], 'username': owner['username'],
              'ce_user_id': owner['user_id'], 'ce_project_id': stock['id'],
              'forge_project_id': rust['id'], 'forge_token': rust['owner']['token']}
    enabled = config | {'submit': {'forge_user_id': actor['id'], 'ref': BRANCH}}
    base = owner['base']
    mutation = submit_payload(document, stock['path'], 'xlarge')
    branch = '/repository/branches/' + BRANCH
    for fixture in stock, rust:
        fixture['call'](fixture['scope'] + '/repository/branches', 'POST', {'branch': BRANCH, 'ref': 'main'}, 201)
        current = fixture['call'](fixture['scope'] + branch)
        assert current['commit']['id'] == fixture['sha'] and not current['protected']

    client = root / 'forge' / 'client'
    (client / 'proof.txt').write_text('Ref comparison fixture\n')
    smoke.git(rust_env, 'add', 'proof.txt', cwd=client)
    smoke.git(rust_env, '-c', 'user.name=Conditional CI Browser QA', '-c', 'user.email=qa@example.invalid',
              'commit', '-m', 'Advance the disposable branch', cwd=client)
    advanced = git(client, 'rev-parse', 'HEAD')

    def push_tip(fixture, env):
        user = fixture['owner']
        smoke.git(env, 'push', fixture['base'] + '/' + fixture['path'] + '.git',
                  'HEAD:refs/heads/' + BRANCH, cwd=client,
                  credentials=smoke.auth(user['username'], user['token']))
        wait_for(lambda: fixture['call'](fixture['scope'] + branch)['commit']['id'] == advanced,
                 'updated branch did not become visible')
        fixture['sha'] = advanced

    with sync_playwright() as driver, driver.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
        push_tip(rust, rust_env)
        save_binding(binding, enabled)
        check_rejected(browser, args.gateway, owner, binding, mutation, stock, rust, [0, 0])
        push_tip(stock, ce_env)

        save_binding(binding, config)
        with ce_browser.gateway(args.gateway, base, base, pipeline_inputs_binding=binding) as (port, _):
            context, page = signed_in(browser, port, owner)
            try:
                run_form(page, owner, stock, rust=False)
                complete(root / 'ce', ce_env, stock, args.runner)
                assert counts(stock, rust) == [1, 0]
            finally:
                context.close()

        save_binding(binding, enabled | {'submit': enabled['submit'] | {'forge_user_id': actor['id'] + 1}})
        check_rejected(browser, args.gateway, owner, binding, mutation, stock, rust, [1, 0])

        save_binding(binding, enabled)
        protected = stock['scope'] + '/protected_branches'
        stock['call'](protected, 'POST', {'name': BRANCH, 'push_access_level': 40, 'merge_access_level': 40}, 201)
        try:
            assert stock['call'](stock['scope'] + branch)['protected']
            check_rejected(browser, args.gateway, owner, binding, mutation, stock, rust, [1, 0])
        finally:
            stock['call'](protected + '/' + BRANCH, 'DELETE', expected=204)

        with ce_browser.gateway(args.gateway, base, base, pipeline_inputs_binding=binding) as (port, _):
            context, page = signed_in(browser, port, owner)
            try:
                invalid = request_preview(page, submit_payload(document, stock['path'], 'small'))
                assert invalid['status'] == 200 and invalid['route'] == 'forge-pipeline-submit', invalid
                payload = invalid['body']['data']['pipelineCreate']
                assert payload['pipeline'] is None and any('list of allowed options' in error for error in payload['errors'])
                assert counts(stock, rust) == [1, 0]
                destination = run_form(page, owner, rust, rust=True)
                complete(root / 'forge', rust_env, rust, args.runner)
                completed = page.goto(destination, wait_until='domcontentloaded')
                assert completed.ok and completed.json()['status'] == 'success'
                assert counts(stock, rust) == [1, 1]
            finally:
                context.close()
            signed_out = ce_browser.browser_context(browser, base, 'desktop', port)
            try:
                assert signed_out.new_page().goto(destination, wait_until='domcontentloaded').status == 403
            finally:
                signed_out.close()

    return {'preview_only_binding_submits_to_ce': True,
            'diverged_forge_ref_rejected_before_write': True,
            'stale_forge_actor_id_rejected_before_write': True,
            'current_ce_protected_branch_rejected_before_write': True,
            'invalid_conditional_option_rejected_without_fallback_or_pipeline': True,
            'original_form_submission_executes_on_forge_with_official_runner': True,
            'original_form_redirects_to_authenticated_forge_json_result': True,
            'signed_out_forge_result_returns_403': True}


def run(args, owner, document):
    assert urlsplit(owner['base']).hostname == '127.0.0.1'
    label = 'gateway-submit-' + uuid4().hex[:8]
    ce_env, rust_env = os.environ.copy(), os.environ.copy()
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        ce_root, rust_root = root / 'ce', root / 'forge'
        ce_root.mkdir()
        rust_root.mkdir()
        with (
            project(ce_root, ce_env, owner['base'], owner, label) as stock,
            forge(rust_root, rust_env, owner['username']) as (base, actor),
            project(rust_root, rust_env, base, actor, label) as rust,
        ):
            assert stock['path'] == rust['path'] and stock['sha'] == rust['sha']
            return exercise(args, owner, root, ce_env, rust_env, stock, rust, document)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'ce', 'upstream', 'runner', 'output'):
        parser.add_argument('--' + name, type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert git(args.upstream, 'diff', 'HEAD', '--', str(MUTATION)) == ''
    owner = json.loads(args.ce.read_text().splitlines()[-1])
    result = run(args, owner, (args.upstream / MUTATION).read_text())
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
