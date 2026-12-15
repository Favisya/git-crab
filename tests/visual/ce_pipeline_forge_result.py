"""Open an original GitLab CE result page for a pipeline stored only in Forge."""
import argparse
import json
import os
from pathlib import Path
import re
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_conditional_pipeline_browser import MARKER, MUTATION, PIN, ce_browser, forge, git, project, smoke
from ce_pipeline_gateway_submit import BRANCH, save_binding, signed_in
from ce_schedule_browser import operation
from ci_deployments import wait_for
from ci_pipeline_details_graphql import DOCUMENT as DETAILS
from ci_pipeline_header_graphql import FRAGMENT, QUERY as HEADER
from ci_pipeline_needs_graphql import DOCUMENT as NEEDS
from ci_rules import run_job

PERMISSIONS = Path('app/assets/javascripts/ci/pipeline_details/graph/graphql/queries/get_pipeline_permissions.query.graphql')
OPERATIONS = {'getPipelineHeaderData', 'getPipelineDetails', 'getPipelinePermissions', 'getPipelineNeeds'}
DATA = {'environment': 'production', 'size': 'xlarge'}


def prepare_refs(root, ce_env, forge_env, stock, rust, customize=None):
    client = root / 'ce' / 'client'
    config = client / '.gitlab-ci.yml'
    env = ce_env | dict.fromkeys(('GIT_AUTHOR_DATE', 'GIT_COMMITTER_DATE'), '2026-11-27T00:00:00Z')

    def commit(content, title):
        config.write_text(content)
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=client)
        smoke.git(env, '-c', 'user.name=Pipeline Result QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', title, cwd=client)
        return git(client, 'rev-parse', 'HEAD')

    def push(reference, sha):
        for target, process_env in ((stock, ce_env), (rust, forge_env)):
            owner = target['owner']
            smoke.git(process_env, 'push', target['base'] + '/' + target['path'] + '.git',
                      'HEAD:refs/heads/' + reference, cwd=client,
                      credentials=smoke.auth(owner['username'], owner['token']))
            branch = target['scope'] + '/repository/branches/' + reference
            wait_for(lambda: target['call'](branch)['commit']['id'] == sha, 'updated branch was not visible')
            assert not target['call'](branch)['protected'] or reference == 'main'

    original = config.read_text()
    assert original.count('\ncheck:\n') == 1
    pilot_code = original.replace('\ncheck:\n', '\nstages: [prepare, test]\ncheck:\n  stage: test\n  needs: [prepare]\n')
    pilot_code += f"\nprepare:\n  stage: prepare\n  tags: ['{stock['tag']}']\n  script: ['echo {MARKER.decode()}']\n"
    donor_code = (f"workflow:\n  rules:\n    - if: '$CI_PIPELINE_SOURCE == \"api\"'\n"
                  f"donor-only:\n  tags: ['{stock['tag']}']\n  script: ['echo stock-donor']\n")
    if customize:
        pilot_code, donor_code = customize(pilot_code, donor_code, stock['tag'])
    pilot_sha = commit(pilot_code, 'Add pilot graph dependency')
    push(BRANCH, pilot_sha)
    donor_sha = commit(donor_code, 'Add a distinct stock template pipeline')
    push('main', donor_sha)
    donor = stock['call'](stock['scope'] + '/pipeline', 'POST', {'ref': 'main'}, 201)
    primer = rust['call'](rust['scope'] + '/pipeline', 'POST', {'ref': 'main'}, 201)
    rust['call'](rust['scope'] + f"/pipelines/{primer['id']}/cancel", 'POST')
    assert donor['sha'] == primer['sha'] == donor_sha and pilot_sha != donor_sha
    assert donor['source'] == primer['source'] == 'api'
    assert donor['iid'] == primer['iid'] == 1
    return donor, pilot_sha


def launch(page, owner, rust, pilot_sha):
    origin = owner['base']
    path = '/' + rust['path']
    response = page.goto(origin + path + '/-/pipelines/new?ref=' + BRANCH, wait_until='domcontentloaded')
    assert response.ok and response.headers.get('x-forge-web') == 'gitlab-ce'

    def dropdown(name):
        return page.get_by_test_id('input-row').filter(
            has=page.get_by_text(name, exact=True)).get_by_test_id('base-dropdown-toggle')

    expect(dropdown('size')).to_have_text('small', timeout=30000)
    dropdown('environment').click()
    page.get_by_role('option', name='production', exact=True).click()
    expect(dropdown('size')).to_have_text('large')
    dropdown('size').click()
    page.get_by_role('option', name='xlarge', exact=True).click()

    prefix = path + '/-/forge-pipelines/'
    with page.expect_response(lambda response: response.request.is_navigation_request()
                              and urlsplit(response.url).path.startswith(prefix), timeout=30000) as arrival:
        with page.expect_response(lambda response: operation(response.request) == 'internalPipelineCreate',
                                  timeout=30000) as submitted:
            page.get_by_test_id('run-pipeline-button').click()
    mutation, destination = submitted.value, arrival.value
    assert mutation.status == 200 and mutation.headers.get('x-forge-web') == 'forge-pipeline-submit'
    assert {item['name']: item['value'] for item in mutation.request.post_data_json['variables']['input']['inputs']} == DATA
    pipeline, = rust['call'](rust['scope'] + '/pipelines?source=web')
    assert pipeline['ref'] == BRANCH and pipeline['sha'] == pilot_sha and pipeline['iid'] > 1
    assert urlsplit(destination.url).path == prefix + str(pipeline['id'])
    assert_page(destination)
    return pipeline, destination.url


def assert_page(response):
    assert response.status == 200 and response.headers.get('x-forge-web') == 'forge-pipeline-result', (
        response.status, response.headers.get('x-forge-web'), urlsplit(response.url).path)
    assert response.headers.get('cache-control') == 'no-store'
    assert response.headers.get('content-type', '').startswith('text/html')


def visible_job_names(page):
    rows = page.locator('[data-testid="ci-job-item"]:visible').get_by_test_id('job-name-row')
    return {row.locator('div[title]').first.get_attribute('title') for row in rows.all()}


def inspect_result(page, destination, row, donor, pilot_sha):
    replies = {}

    def record(response):
        name = operation(response.request)
        if name in OPERATIONS:
            replies[name] = response

    page.on('response', record)
    try:
        assert_page(page.goto(destination, wait_until='domcontentloaded'))
        entry = page.locator('script[src*="/assets/webpack/pages.projects.pipelines.show."]')
        expect(entry).to_have_count(1)
        expect(page).to_have_title(re.compile(rf"^Pipeline #{row['id']} ·"))
        cable = page.locator('meta[name="action-cable-url"]')
        expect(cable).to_have_attribute('content', urlsplit(destination).path + '/cable')
        main = page.locator('main')
        expect(main.get_by_role('heading', name=f"#{row['id']}", exact=True)).to_be_visible(timeout=30000)
        expect(main.get_by_role('link', name='Passed', exact=True)).to_have_attribute('href', urlsplit(destination).path)
        expect(main).to_contain_text('Add pilot graph dependency')
        expect(main.get_by_role('link', name=pilot_sha[:8], exact=True)).to_be_visible()
        expect(main.get_by_role('button', name='branch', exact=True)).to_be_visible()
        expect(main.get_by_role('tab', name='Pipeline', exact=True)).to_be_visible()
        expect(main.get_by_text('prepare', exact=True).first).to_be_visible()
        expect(main.get_by_text('check', exact=True).first).to_be_visible()
        assert visible_job_names(page) == {'prepare', 'check'}
        expect(page.get_by_role('button', name='Delete the pipeline')).to_have_count(0)
        expect(main.locator('a[href*="/-/jobs/"],a[href$="/retry"]')).to_have_count(0)
        breadcrumbs = page.get_by_role('navigation', name='Breadcrumb')
        expect(breadcrumbs.get_by_role('link', name=f"#{donor['id']}", exact=True)).to_have_count(0)
        result_link = breadcrumbs.get_by_role('link', name=f"#{row['id']}", exact=True)
        expect(result_link).to_have_attribute('href', urlsplit(destination).path)
        expect(main.get_by_text('donor-only', exact=True)).to_have_count(0)

        layer = main.get_by_role('button', name='Job dependencies', exact=True)
        with page.expect_response(lambda response: operation(response.request) == 'getPipelineNeeds', timeout=30000):
            layer.click()
        toggle = main.get_by_role('switch', name='Show dependencies')
        expect(toggle).to_be_visible()
        toggle.click()
        expect(main.locator('#link-svg path[d]')).to_have_count(1, timeout=30000)
        assert visible_job_names(page) == {'prepare', 'check'}
        assert replies.keys() == OPERATIONS, replies.keys()
        for response in replies.values():
            assert response.status == 200 and response.headers.get('cache-control') == 'no-store'
            assert response.headers.get('x-forge-web') == 'forge-pipeline-result-graphql'
            assert response.request.post_data_json['variables']['iid'] == str(row['iid'])
            assert response.request.all_headers().get('referer') == destination
            result = response.json()
            selected = result['data']['project']['pipeline']
            assert not result.get('errors') and selected['id'] == f"gid://gitlab/Ci::Pipeline/{row['id']}"
            assert selected['id'] != f"gid://gitlab/Ci::Pipeline/{donor['id']}"
    finally:
        page.remove_listener('response', record)

    json_result = page.evaluate('''async () => {
      const response = await fetch(window.location.pathname, { headers: { Accept: 'application/json' } });
      return { code: response.status, source: response.headers.get('x-forge-web'), value: await response.json() };
    }''')
    assert json_result['code'] == 200 and json_result['source'] == 'forge-pipeline-status'
    data = json_result['value']
    assert data['id'] == row['id'] and data['sha'] == pilot_sha and data['status'] == 'success' and data['source'] == 'web'
    assert 'web_url' not in data


def paired(args, owner, root, ce_env, forge_env, stock, rust, browser):
    assert stock['path'] == rust['path'] and stock['sha'] == rust['sha']
    donor, pilot_sha = prepare_refs(root, ce_env, forge_env, stock, rust)
    binding = root / 'binding.json'
    save_binding(binding, {'forge_origin': rust['base'], 'project_path': stock['path'], 'username': owner['username'],
                           'ce_user_id': owner['user_id'], 'ce_project_id': stock['id'],
                           'forge_project_id': rust['id'], 'forge_token': rust['owner']['token'],
                           'submit': {'forge_user_id': rust['call']('/user')['id'], 'ref': BRANCH},
                           'result': {'ce_pipeline_id': donor['id']}})
    origin = owner['base']
    with ce_browser.gateway(args.gateway, origin, origin, pipeline_inputs_binding=binding) as (port, _):
        context, page = signed_in(browser, port, owner)
        try:
            row, destination = launch(page, owner, rust, pilot_sha)
            assert row['id'] != donor['id'] and row['iid'] != donor['iid']
            run_job(root / 'forge', forge_env, rust['base'], rust['owner']['token'], rust['id'], BRANCH,
                    rust['tag'], args.runner, {'prepare', 'check'}, trace_marker=MARKER, pipeline_source='web')
            wait_for(lambda: rust['call'](rust['scope'] + f"/pipelines/{row['id']}")['status'] == 'success',
                     'Forge pipeline did not reach success')
            inspect_result(page, destination, row, donor, pilot_sha)

            donor_url = origin + '/' + stock['path'] + f"/-/pipelines/{donor['id']}"
            ordinary = page.goto(donor_url, wait_until='domcontentloaded')
            assert ordinary.ok and ordinary.headers.get('x-forge-web') == 'gitlab-ce'
            expect(page.locator('main').get_by_role('heading', name=f"#{donor['id']}", exact=True)).to_be_visible()
            expect(page.get_by_text('donor-only', exact=True).first).to_be_visible(timeout=30000)
            remaining, = stock['call'](stock['scope'] + '/pipelines')
            assert remaining['id'] == donor['id'] and remaining['sha'] == donor['sha'] and remaining['source'] == 'api'
            assert stock['call'](stock['scope'] + '/pipelines?source=web') == []
        finally:
            context.close()
        signed_out = ce_browser.browser_context(browser, origin, 'desktop', port)
        try:
            response = signed_out.new_page().goto(destination, wait_until='domcontentloaded')
            assert response.status == 403 and response.headers.get('x-forge-web') is None
        finally:
            signed_out.close()

    return {'upstream': PIN, 'forge_commit': pilot_sha, 'browser_form_inputs': DATA,
            'unchanged_original_ce_pipeline_header_and_graph': True, 'forge_browser_graphql_operations': sorted(OPERATIONS),
            'forge_official_runner_successful_jobs': 2, 'dependency_links': 1,
            'ce_template_global_id_iid_and_commit_distinct_from_forge_result': True,
            'ordinary_ce_template_still_renders_one_stock_job': True, 'signed_out_html_denied': True,
            'scoped_json_status_preserved': True, 'job_links_and_destroy_action_absent': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'ce', 'upstream', 'runner', 'output'):
        parser.add_argument('--' + name, required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert git(args.upstream, 'diff', 'HEAD', '--', *map(str, (MUTATION, HEADER, FRAGMENT, DETAILS, NEEDS, PERMISSIONS))) == ''
    owner = json.loads(args.ce.read_text().splitlines()[-1])
    assert urlsplit(owner['base']).hostname == '127.0.0.1'
    label = 'forge-result-' + uuid4().hex[:8]
    ce_env, forge_env = os.environ.copy(), os.environ.copy()
    with tempfile.TemporaryDirectory() as temporary, sync_playwright() as driver:
        root = Path(temporary)
        ce_root, forge_root = root / 'ce', root / 'forge'
        ce_root.mkdir()
        forge_root.mkdir()
        with (project(ce_root, ce_env, owner['base'], owner, label) as stock,
              forge(forge_root, forge_env, owner['username']) as (base, actor),
              project(forge_root, forge_env, base, actor, label) as rust,
              driver.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser):
            result = paired(args, owner, root, ce_env, forge_env, stock, rust, browser)
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
