"""Compare project and pipeline variable expansion in GitLab CI include locations."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import re
from urllib.parse import quote, urlencode
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

MARKER = b'include-settings-runner-verified'


def run_from_browser(base, actor, env, project, reference, stock):
    from playwright.sync_api import expect, sync_playwright

    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=env.get('CHROMIUM'))
        try:
            page = browser.new_page(locale='en-US')
            if stock:
                page.goto(base + '/users/sign_in')
                page.locator('[name="user[login]"]').fill(actor)
                page.locator('[name="user[password]"]').fill(env['QA_PASSWORD'])
                page.get_by_test_id('sign-in-button').click()
                expect(page).not_to_have_url(re.compile(r'/users/sign_in(?:\?|$)'))
            else:
                from work_item_session import password, sign_in

                sign_in(page, base, actor, password(env, actor))
            pipelines = base + '/' + project['path_with_namespace'] + '/-/pipelines'
            page.goto(pipelines + '/new')
            expect(page.get_by_role('heading', name='Run new pipeline')).to_be_visible()
            picker = page.locator('#pipeline-ref-label')
            picker.get_by_test_id('base-dropdown-toggle').click()
            picker.get_by_test_id('listbox-search-input').fill(reference)
            picker.get_by_role('option', name=reference, exact=True).click()
            row = page.get_by_test_id('ci-variable-row-container').first
            row.get_by_test_id('pipeline-form-ci-variable-key-field').fill('INCLUDE_VARIANT')
            row.get_by_test_id('pipeline-form-ci-variable-value-field').fill('web_form')
            page.get_by_test_id('run-pipeline-button').click()
            expect(page).to_have_url(re.compile(re.escape(pipelines) + r'/[0-9]+$'), timeout=30000)
            return int(page.url.rsplit('/', 1)[1])
        finally:
            browser.close()


def exercise(root, env, base, actor, token, args):
    label = 'include-settings-' + uuid4().hex[:8]
    ref = label + '-topic'

    def call(path, method='GET', data=None, expected=200, credential=token):
        status, value = api(base, credential, path, method, data)
        assert status == expected, (method, path, status, expected)
        return value

    def publish(project, branch, directory, files):
        work = root / directory
        smoke.git(env, 'init', '-b', branch, work)
        for path, contents in files.items():
            file = work / path
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(contents)
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=Include QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'CI location expansion fixture', cwd=work)
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  f'HEAD:refs/heads/{branch}', credentials=smoke.auth(actor, token), cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')

        def branch_ready():
            status, record = api(base, token, f"/projects/{project['id']}/repository/branches/{branch}")
            return status == 200 and record['commit']['id'] == sha

        wait_for(branch_ready, 'pushed CI include branch did not become visible')
        return sha

    def job(name):
        script = [f'echo {MARKER.decode()}']
        if args.group:
            script[:0] = ['test "$GROUP_RUNNER_VALUE" = inherited',
                          'test -z "${GROUP_PROTECTED_VALUE:-}"']
        return f'{name}:\n  script:\n' + ''.join(f'    - {line}\n' for line in script)

    def lint(config, credential=token):
        return call(path + '/ci/lint', 'POST', {
            'content': config, 'ref': ref, 'dry_run': True, 'include_jobs': True,
        }, credential=credential)

    with ExitStack() as cleanup:
        def project(suffix, namespace=None):
            record = call('/projects', 'POST', {
                'name': label + '-' + suffix, 'visibility': 'private', 'initialize_with_readme': True,
                'default_branch': 'main', 'auto_devops_enabled': False,
                'ci_pipeline_variables_minimum_override_role': 'maintainer',
                **({'namespace_id': namespace} if namespace else {}),
            }, 201)
            cleanup.callback(call, f"/projects/{record['id']}", 'DELETE', expected=202)
            return record

        subgroup = None
        if args.group:
            existing_parent = env.get('QA_GROUP_ID') if args.base else None
            if existing_parent:
                parent = call(f'/groups/{int(existing_parent)}')
                assert parent['visibility'] == 'private' and parent['parent_id'] is None
                # The test archives and deletes this fixture, including its subgroups.
                assert re.fullmatch(r'include-settings-fixture-[a-f0-9]{10}', parent['full_path'])
            else:
                parent = call('/groups', 'POST',
                              {'name': label, 'path': label, 'visibility': 'private'}, 201)
            parent_path = f"/groups/{parent['id']}"
            if args.base:
                cleanup.callback(call, parent_path, 'DELETE', expected=202)
            subgroup = call('/groups', 'POST', {'name': label + '-nested', 'path': label + '-nested',
                            'parent_id': parent['id'], 'visibility': 'private'}, 201)
            group_variables = f"/groups/{subgroup['id']}/variables"
            call(group_variables, 'POST', {'key': 'INCLUDE_VARIANT', 'value': 'old'}, 201)
            call(group_variables + '/INCLUDE_VARIANT', 'PUT', {'value': 'default'})
            call(group_variables, 'POST', {'key': 'INCLUDE_VARIANT', 'value': 'env-scoped',
                                           'environment_scope': 'production'}, 201)
            assert call(f"/groups/{quote(subgroup['full_path'], safe='')}/variables/INCLUDE_VARIANT?"
                        + urlencode({'filter[environment_scope]': '*'}))['value'] == 'default'
            call(group_variables + '/INCLUDE_VARIANT', expected=409)
            call(group_variables, 'POST', {'key': 'QA_REMOVED', 'value': 'remove'}, 201)
            call(group_variables + '/QA_REMOVED', 'DELETE', expected=204)
            assert sorted(row['key'] for row in call(group_variables)) == ['INCLUDE_VARIANT', 'INCLUDE_VARIANT']

        template = project('template')
        consumer = project('consumer', subgroup['id'] if subgroup else None)
        path = f"/projects/{consumer['id']}"
        variants = ['default', 'api', 'scheduled', 'triggered']
        if args.web:
            variants.append('web_form')
        pinned = publish(template, ref, 'template', {
            'entry.yml': "include: {local: 'nested/${INCLUDE_VARIANT}.yml'}\n",
            **{f'nested/{variant}.yml': job(f'template_{variant}')
               for variant in variants},
        })
        settings = {
            'INCLUDE_PROJECT': template['path_with_namespace'],
            'INCLUDE_REF': pinned,
            'INCLUDE_ENTRY': '/entry.yml',
            'INCLUDE_VARIANT': 'default',
        }
        if args.group:
            ancestor_values = settings | {'INCLUDE_VARIANT': 'root', 'INCLUDE_ENTRY': '/wrong.yml',
                                          'GROUP_RUNNER_VALUE': 'inherited'}
            for key, value in ancestor_values.items():
                call(parent_path + '/variables', 'POST', {'key': key, 'value': value}, 201)
            call(parent_path + '/variables', 'POST', {
                'key': 'GROUP_PROTECTED_VALUE', 'value': 'protected-fixture', 'protected': True,
            }, 201)
            settings = {'INCLUDE_ENTRY': '/entry.yml'}
        for key, value in settings.items():
            call(path + '/variables', 'POST', {'key': key, 'value': value}, 201)

        config = f"""default:
  tags: [{label}]
include:
  - project: '$INCLUDE_PROJECT'
    ref: '%INCLUDE_REF%'
    file: ['${{INCLUDE_ENTRY}}']
  - local: 'local/$INCLUDE_VARIANT.yml'
variables:
  INCLUDE_VARIANT: unavailable-before-include
"""
        sha = publish(consumer, ref, 'consumer', {
            '.gitlab-ci.yml': config,
            **{f'local/{variant}.yml': job(f'local_{variant}') for variant in variants},
        })
        simulated = lint(config)
        assert simulated['valid'], simulated['errors']
        assert {job['name'] for job in simulated['jobs']} == {'template_default', 'local_default'}
        entries = {entry['location'].lstrip('/'): entry for entry in simulated['includes']}
        assert entries.keys() == {'entry.yml', 'nested/default.yml', 'local/default.yml'}
        assert entries['entry.yml']['extra'] == {'project': template['path_with_namespace'], 'ref': pinned}
        assert entries['nested/default.yml']['context_sha'] == pinned

        if args.base:
            peer = env['QA_PEER_TOKEN']
        else:
            peer = smoke.run(smoke.BINARY, 'create-user', 'include-peer', env=env).stdout.decode().strip()
        peer_id = call('/user', credential=peer)['id']
        call(path + '/members', 'POST', {'user_id': peer_id, 'access_level': 30}, 201)
        if args.group:
            assert api(base, peer, parent_path + '/variables')[0] in (403, 404)
            call(parent_path + '/members', 'POST', {'user_id': peer_id, 'access_level': 40}, 201)
            call(group_variables, expected=403, credential=peer)
            call(group_variables, 'POST', {'key': 'DENIED_FIXTURE', 'value': 'denied'}, 403, peer)
        denied = lint(config, peer)
        assert not denied['valid'] and not denied['jobs'] and denied['errors']
        call(f"/projects/{template['id']}/members", 'POST', {'user_id': peer_id, 'access_level': 20}, 201)
        assert lint(config, peer)['valid']

        def run(variant, source):
            jobs = {f'local_{variant}', f'template_{variant}'}
            assert run_job(root, env, base, token, consumer['id'], ref, label, args.runner, jobs,
                           trace_marker=MARKER, pipeline_source=source)

        run('default', 'push')
        data = {'ref': ref, 'variables': [{'key': 'INCLUDE_VARIANT', 'value': 'api'}]}
        call(path + '/pipeline', 'POST', data, 201)
        run('api', 'api')

        schedule = call(path + '/pipeline_schedules', 'POST', {
            'description': label, 'ref': ref, 'cron': '0 0 1 1 *', 'cron_timezone': 'UTC', 'active': False,
        }, 201)
        schedule_path = path + f"/pipeline_schedules/{schedule['id']}"
        call(schedule_path + '/variables', 'POST', {'key': 'INCLUDE_VARIANT', 'value': 'scheduled'}, 201)
        call(schedule_path + '/play', 'POST', expected=201)
        run('scheduled', 'schedule')

        trigger = call(path + '/triggers', 'POST', {'description': label}, 201)
        try:
            fields = {'ref': ref, 'token': trigger['token'], 'variables[INCLUDE_VARIANT]': 'triggered'}
            request = Request(base + '/api/v4' + path + '/trigger/pipeline', method='POST',
                              headers={'Content-Type': 'application/x-www-form-urlencoded'},
                              data=urlencode(fields).encode())
            with urlopen(request, timeout=30) as response:
                assert response.status == 201 and json.load(response)['source'] == 'trigger'
            run('triggered', 'trigger')
        finally:
            call(path + f"/triggers/{trigger['id']}", 'DELETE', expected=204)

        report = {'project_settings_select_project_pinned_ref_and_nested_paths': True,
                  'private_template_still_requires_repository_access': True,
                  'official_runner_executes_push_api_schedule_and_trigger_variants': True}
        if args.group:
            assert call(parent_path + '/archive', 'POST')['archived']
            try:
                call(group_variables, expected=403)
                call(group_variables, 'POST', {'key': 'ARCHIVED', 'value': 'denied'}, 403)
            finally:
                assert call(parent_path + '/unarchive', 'POST')['archived'] is False
            report.update(owner_manages_group_variables_with_scoped_lookup=True,
                          group_maintainer_cannot_read_or_mutate_variables=True,
                          archived_ancestor_disallows_variable_management=True,
                          inherited_group_variables_resolve_includes_and_reach_runner=True,
                          project_and_nearest_group_precedence_and_scope_match=True)
        if args.web:
            pipeline_id = run_from_browser(base, actor, env, consumer, ref, bool(args.base))
            result = call(path + f'/pipelines/{pipeline_id}')
            assert (result['source'], result['ref'], result['sha']) == ('web', ref, sha), result
            run('web_form', 'web')
            report['browser_override_selects_local_and_private_includes_with_official_runner'] = True
        if not args.base:
            secret = 'test-secret-' + uuid4().hex
            scope = 'group' if args.group else 'project'
            store = group_variables if args.group else path + '/variables'
            call(store, 'POST', {'key': 'INCLUDE_SECRET', 'value': secret, 'masked': True}, 201)
            rejected = lint("include: {local: '$INCLUDE_SECRET.yml'}")
            assert not rejected['valid'] and not rejected['jobs']
            assert secret not in json.dumps(rejected)
            report[f'masked_{scope}_value_is_absent_from_include_errors'] = True
        return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE using QA_USERNAME, QA_TOKEN and QA_PEER_TOKEN')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--web', action='store_true', help='Also submit the browser form (stock CE requires QA_PASSWORD)')
    parser.add_argument('--group', action='store_true', help='Use inherited CI variables for a nested group project')
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-include-settings-') as (root, env, base, actor, token):
        result = exercise(root, env, base, actor, token, args)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
    print('PASS: project, API, schedule and trigger variables in CI include locations with official Runner')
    if args.web:
        print('PASS: Chromium form selects CI include locations and the official Runner executes both jobs')
    if args.group:
        print('PASS: nested group precedence, variable permissions and inheritance into CI Lint and Runner')
