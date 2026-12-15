"""Verify original Run pipeline inputs through the Rust gateway using a CE session."""
import argparse
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_conditional_pipeline_browser import ce_browser, forge, git, PIN, project
from ce_schedule_browser import operation

DOCUMENT = Path('app/assets/javascripts/ci/common/pipeline_inputs/graphql/queries/'
                'pipeline_creation_inputs.query.graphql')
OPERATION = 'ciPipelineCreationInputs'


def request_preview(page, payload, csrf=True):
    return page.evaluate('''async ({ payload, csrf }) => {
      const headers = { 'Content-Type': 'application/json' };
      if (csrf) headers['X-CSRF-Token'] = document.querySelector('meta[name="csrf-token"]').content;
      const res = await fetch('/api/graphql', { method: 'POST', headers, body: JSON.stringify(payload) });
      return { status: res.status, route: res.headers.get('x-forge-web'), body: await res.json() };
    }''', {'payload': payload, 'csrf': csrf})


def exercise(browser, binary, binding, ce, fixture, document, token):
    origin = ce['base']
    query = {'query': document, 'operationName': OPERATION,
             'variables': {'fullPath': fixture['path'], 'ref': 'main'}}
    with ce_browser.gateway(binary, origin, origin, pipeline_inputs_binding=binding) as (port, _):
        context = ce_browser.browser_context(browser, origin, 'desktop', port)
        page = context.new_page()
        try:
            ce_browser.sign_in(page, ce, origin, proxied=True)
            with page.expect_response(lambda response: operation(response.request) == OPERATION,
                                      timeout=30000) as preview:
                assert page.goto(origin + '/' + fixture['path'] + '/-/pipelines/new',
                                 wait_until='domcontentloaded').ok
            result = preview.value
            assert result.status == 200 and result.headers['x-forge-web'] == 'forge-pipeline-inputs'
            assert result.headers['cache-control'] == 'no-store'
            assert token not in result.text() and all(token not in value for value in result.headers.values())
            selected = result.json()['data']
            assert set(selected) == {'project'}
            assert selected['project']['id'] == f"gid://gitlab/Project/{fixture['id']}"

            def dropdown(name):
                return page.get_by_test_id('input-row').filter(
                    has=page.get_by_text(name, exact=True)).get_by_test_id('base-dropdown-toggle')

            expect(dropdown('environment')).to_have_text('development', timeout=30000)
            expect(dropdown('size')).to_have_text('small')
            dropdown('environment').click()
            page.get_by_role('option', name='production', exact=True).click()
            expect(dropdown('size')).to_have_text('large')

            ordinary = request_preview(page, {'query': '{ currentUser { username } }'})
            assert ordinary == {'status': 200, 'route': 'gitlab-ce',
                                'body': {'data': {'currentUser': {'username': ce['username']}}}}, ordinary
            other = request_preview(page, query | {'variables': query['variables'] | {
                'fullPath': fixture['path'] + '-unbound',
            }})
            assert other['status'] == 200 and other['route'] == 'gitlab-ce', other
            denied = request_preview(page, query, csrf=False)
            assert denied['status'] == 403 and denied['route'] is None, denied

        finally:
            context.close()

        signed_out = ce_browser.browser_context(browser, origin, 'desktop', port)
        try:
            page = signed_out.new_page()
            assert page.goto(origin + '/users/sign_in', wait_until='domcontentloaded').ok
            denied = request_preview(page, query)
            assert denied['status'] == 403 and denied['route'] is None, denied
        finally:
            signed_out.close()

    # A stale project binding is denied even for the same signed-in actor.
    configuration = json.loads(binding.read_text())
    configuration['forge_project_id'] += 1
    binding.write_text(json.dumps(configuration))
    with ce_browser.gateway(binary, origin, origin, pipeline_inputs_binding=binding) as (port, _):
        context = ce_browser.browser_context(browser, origin, 'desktop', port)
        try:
            page = context.new_page()
            ce_browser.sign_in(page, ce, origin, proxied=True)
            denied = request_preview(page, query)
            assert denied['status'] == 403 and denied['route'] is None, denied
        finally:
            context.close()

    return {
        'original_form_received_conditional_preview_from_gateway': True,
        'ce_project_id_preserved': True,
        'api_credential_absent_from_browser_response': True,
        'ordinary_queries_and_unbound_projects_stay_on_ce': True,
        'signed_out_or_missing_csrf_denied_without_fallback': True,
        'stale_forge_project_id_denied_without_fallback': True,
    }


def run(args, ce):
    ce['base'] = ce['base'].rstrip('/')
    assert urlsplit(ce['base']).hostname == '127.0.0.1'
    label = 'pipeline-gateway-' + uuid4().hex[:8]
    ce_env, forge_env = os.environ.copy(), os.environ.copy()
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        ce_root, forge_root = root / 'ce', root / 'forge'
        ce_root.mkdir()
        forge_root.mkdir()
        with (
            project(ce_root, ce_env, ce['base'], ce, label) as stock,
            forge(forge_root, forge_env, ce['username']) as (base, actor),
            project(forge_root, forge_env, base, actor, label) as rust,
        ):
            assert stock['path'] == rust['path'] and stock['sha'] == rust['sha']
            binding = root / 'pilot.json'
            with os.fdopen(os.open(binding, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), 'w') as file:
                json.dump({'forge_origin': base, 'project_path': stock['path'], 'username': ce['username'],
                           'ce_user_id': ce['user_id'], 'ce_project_id': stock['id'],
                           'forge_project_id': rust['id'], 'forge_token': actor['token']}, file)
            with sync_playwright() as driver, driver.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                result = exercise(browser, args.gateway, binding, ce, stock,
                                  (args.upstream / DOCUMENT).read_text(), actor['token'])
            assert stock['call'](stock['scope'] + '/pipelines?source=web') == []
            assert rust['call'](rust['scope'] + '/pipelines?source=web') == []
            return result | {'preview_has_no_pipeline_side_effects': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'ce', 'upstream', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert git(args.upstream, 'diff', 'HEAD', '--', str(DOCUMENT)) == ''
    result = run(args, json.loads(args.ce.read_text().splitlines()[-1]))
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
