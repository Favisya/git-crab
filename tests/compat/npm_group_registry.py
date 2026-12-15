"""Compare default GitLab group and instance npm selection and project access."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import shlex
import subprocess
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.parse import quote
from urllib.request import Request, build_opener
from uuid import uuid4

from ci_deployments import wait_for
from ci_rules import run_job
from npm_project_registry import NoRedirect
from run import PIN, api, git, server, smoke


def exercise(root, env, base, username, token, args):
    suffix = uuid4().hex[:8]
    label = ('npm-instance-' if args.instance else 'npm-group-') + suffix
    scope = label if args.instance else 'fixture-' + suffix
    name = f'@{scope}/widget'
    encoded_name = quote(name, safe='@')
    peer = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'npm-group-peer', env=env).stdout.decode().strip()
    opener = build_opener(NoRedirect)

    def rest(path, method='GET', data=None, expected=200, credential=token):
        status, value = api(base, credential, path, method, data)
        assert status == expected, (method, path, status, expected)
        return value

    def request(url, credential=None, method='GET', data=None):
        assert url.startswith(base + '/api/v4/')
        headers = {'Authorization': f'Bearer {credential}'} if credential else {}
        if data is not None:
            headers['Content-Type'] = 'application/json'
        try:
            response = opener.open(Request(url, method=method, headers=headers,
                                           data=json.dumps(data).encode() if data is not None else None),
                                   timeout=15)
        except HTTPError as error:
            response = error
        with response:
            return response.status, response.read(), response.headers

    def npm(cwd, registry, credential, *command):
        config = cwd / '.npmrc'
        content = f'registry={registry}\n@{scope}:registry={registry}\n'
        if credential:
            content += f"//{registry.split('://', 1)[1]}:_authToken=${{QA_NPM_TOKEN}}\n"
        config.write_text(content)
        config.chmod(0o600)
        proc = subprocess.run([args.npm, *command, '--ignore-scripts', '--no-audit', '--no-fund',
                               '--fetch-retries=0', '--cache', str(cwd / '.npm-cache')],
                              cwd=cwd, env=env | {'QA_NPM_TOKEN': credential or '',
                                                   'NPM_CONFIG_USERCONFIG': str(config)},
                              text=True, capture_output=True, timeout=30)
        output = proc.stdout + proc.stderr
        assert proc.returncode == 0, (command, output.replace(credential, '[redacted]') if credential else output)

    def project_registry(project):
        return f"{base}/api/v4/projects/{project['id']}/packages/npm/"

    def visible(registry, version, credential=token, package=name):
        status, data, _ = request(registry + quote(package, safe='@'), credential)
        if status == 200:
            metadata = json.loads(data)
            if version in metadata['versions']:
                return metadata
        return None

    def publish(project, version, package=name):
        work = root / ('publish-' + uuid4().hex[:8])
        work.mkdir()
        (work / 'package.json').write_text(json.dumps({'name': package, 'version': version, 'main': 'index.js'}))
        (work / 'index.js').write_text(f'module.exports = "{version}"\n')
        registry = project_registry(project)
        npm(work, registry, token, 'publish')
        wait_for(lambda: visible(registry, version, package=package),
                 f'{version} did not become installable', timeout=45)

    def install(registry, credential, version, package=name):
        work = root / ('install-' + uuid4().hex[:8])
        work.mkdir()
        (work / 'package.json').write_text('{"name":"group-fixture","version":"1.0.0","private":true}')
        npm(work, registry, credential, 'install', package)
        dependency = work / 'node_modules' / package
        assert json.loads((dependency / 'package.json').read_text())['version'] == version
        assert f'"{version}"' in (dependency / 'index.js').read_text()

    def from_project(registry, project, versions, credential=token, package=name):
        record = wait_for(lambda: visible(registry, versions[-1], credential, package), 'wrong npm project')
        assert set(record['versions']) == set(versions), record['versions'].keys()
        for version in record['versions'].values():
            assert version['dist']['tarball'].startswith(project_registry(project))
        return record

    def runner_install(project, registry):
        work = root / 'repo'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / 'package.json').write_text('{"name":"runner-fixture","version":"1.0.0","private":true}')
        (work / '.gitlab-ci.yml').write_text(f"""workflow:
  rules:
    - if: '$CI_PIPELINE_SOURCE == "api"'
npm_namespace_install:
  tags: ['{label}']
  script:
    - |
      cat > .npmrc <<'NPMRC'
      registry={registry}
      @{scope}:registry={registry}
      //{registry.split('://', 1)[1]}:_authToken=${{CI_JOB_TOKEN}}
      //{project_registry(project).split('://', 1)[1]}:_authToken=${{CI_JOB_TOKEN}}
      NPMRC
      {shlex.quote(args.npm)} install {name} --ignore-scripts --no-audit --fetch-retries=0
      node -e 'if (require("{name}/package.json").version !== "2.1.0") process.exit(1)'
      echo npm-namespace-job-token-verified
""")
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=Registry QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Install from group npm registry', cwd=work)
        remote = base + '/' + project['path_with_namespace'] + '.git'
        smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', cwd=work, credentials=smoke.auth(username, token))
        path = f"/projects/{project['id']}"
        wait_for(lambda: api(base, token, path + '/repository/branches/main')[0] == 200,
                 'Runner fixture branch was not ready')
        rest(path + '/pipeline', 'POST', {'ref': 'main'}, 201)
        run_job(root, env, base, token, project['id'], 'main', label, args.runner, {'npm_namespace_install'},
                trace_marker=b'npm-namespace-job-token-verified', pipeline_source='api')

    with ExitStack() as cleanup:
        def delete_project(project_id):
            path = f'/projects/{project_id}'
            if args.base and args.instance:
                # CE renames a group when scheduling deletion and checks for npm scopes.
                for package in rest(path + '/packages?package_type=npm'):
                    rest(path + f"/packages/{package['id']}", 'DELETE', expected=204)
            rest(path, 'DELETE', expected=202)

        def create_group(path, visibility='public', parent=None):
            fields = {'name': path, 'path': path, 'visibility': visibility}
            if parent:
                fields['parent_id'] = parent['id']
            group = rest('/groups', 'POST', fields, 201)
            if args.base and not parent:
                cleanup.callback(rest, f"/groups/{group['id']}", 'DELETE', expected=202)
            return group

        outside = None
        if args.instance:
            unrelated_group = create_group(label + '-external')
            outside = create_group(label, parent=unrelated_group)
        group = create_group(label)
        subgroup = create_group('private', 'private', group)

        def project(project_name, visibility, namespace=None):
            details = {'name': project_name, 'visibility': visibility, 'auto_devops_enabled': False}
            if namespace:
                details['namespace_id'] = namespace['id']
            result = rest('/projects', 'POST', details, 201)
            cleanup.callback(delete_project, result['id'])
            return result

        public = project('public', 'public', group)
        private = project('private', 'private', subgroup)
        unrelated = project(label + '-external', 'private', outside)
        group_registry = f"{base}/api/v4/groups/{group['id']}/-/packages/npm/"
        by_path = f"{base}/api/v4/groups/{quote(group['full_path'], safe='')}/-/packages/npm/"
        child = f"{base}/api/v4/groups/{quote(subgroup['full_path'], safe='')}/-/packages/npm/"
        instance = f"{base}/api/v4/packages/npm/"
        registry = instance if args.instance else group_registry

        publish(public, '1.0.0')
        from_project(group_registry, public, ['1.0.0'], None)
        from_project(registry, public, ['1.0.0'], None)
        install(registry, None, '1.0.0')
        publish(private, '2.0.0')
        publish(private, '2.1.0')
        publish(unrelated, '9.0.0')
        view = from_project(registry, private, ['2.0.0', '2.1.0'])
        assert from_project(by_path, private, ['2.0.0', '2.1.0'])['dist-tags'] == view['dist-tags']
        assert request(registry + encoded_name)[0] in (401, 403, 404)
        assert request(child + encoded_name, peer)[0] in (401, 403, 404)
        assert request(view['versions']['2.1.0']['dist']['tarball'], peer)[0] in (401, 403, 404)
        peer_user = rest('/user', credential=peer)
        private_path = f"/projects/{private['id']}"
        members = private_path + '/members'
        rest(members, 'POST', {'user_id': peer_user['id'], 'access_level': 20}, 201)
        from_project(child, private, ['2.0.0', '2.1.0'], peer)
        install(instance if args.instance else by_path, peer, '2.1.0')
        tags = (instance if args.instance else child) + '-/package/' + encoded_name + '/dist-tags'
        status, data, _ = request(tags, peer)
        assert status == 200 and json.loads(data) == {'latest': '2.1.0'}
        assert request(tags + '/candidate', peer, 'PUT', '2.0.0')[0] in (401, 403, 404)
        rest(members + f"/{peer_user['id']}", 'PUT', {'access_level': 30})
        assert request(tags + '/candidate', peer, 'PUT', '2.0.0')[0] == 204

        def has_candidate():
            return visible(project_registry(private), '2.0.0')['dist-tags'].get('candidate') == '2.0.0'

        wait_for(has_candidate, 'group tag was not written to the selected project')
        assert request(tags + '/candidate', peer, 'DELETE')[0] == 403
        assert request(tags + '/candidate', token, 'DELETE')[0] == 204
        if args.runner:
            runner_install(private, instance if args.instance else child)
        if not args.base:
            rest(private_path + '/archive', 'POST', expected=201)
            assert request(tags + '/candidate', token, 'PUT', '2.0.0')[0] == 403
            assert request(registry + encoded_name, peer)[0] == 200
            rest(private_path + '/unarchive', 'POST', expected=201)

        publish(public, '1.1.0')
        from_project(registry, public, ['1.0.0', '1.1.0'], None)
        from_project(child, private, ['2.0.0', '2.1.0'], peer)
        install(registry, None, '1.1.0')
        if args.instance:
            personal = project(label + '-personal', 'private')
            personal_name = f'@{username}/personal-widget-{suffix}'
            publish(personal, '4.0.0', personal_name)
            from_project(instance, personal, ['4.0.0'], package=personal_name)
            private_denial = {}
            for caller, credential in [('anonymous', None), ('nonmember', peer), ('unknown', 'unrecognized-fixture-credential')]:
                status, _, headers = request(instance + quote(personal_name, safe='@'), credential)
                assert headers.get('Location') is None
                private_denial[caller] = status
            assert private_denial == {'anonymous': 401, 'nonmember': 404, 'unknown': 401}
            install(instance, token, '4.0.0', personal_name)

            def forwarding_status(package, safe=''):
                destination = 'https://registry.npmjs.org/' + package
                url = instance + quote(package, safe=safe) + '?probe=registry-only'
                for credential in (None, token, 'unrecognized-fixture-credential'):
                    status, data, headers = request(url, credential)
                    if args.forwarding_disabled:
                        assert status == 404 and headers.get('Location') is None
                    else:
                        assert status == 302 and headers['Location'] == destination
                        assert headers.get_content_type() == 'text/plain'
                        assert json.loads(data) == f'This resource has been moved temporarily to {destination}.'
                head_status, data, headers = request(url, token, 'HEAD')
                assert not data
                if args.forwarding_disabled:
                    assert head_status == 404 and headers.get('Location') is None
                else:
                    assert head_status == 303 and headers['Location'] == destination
                tags = instance + '-/package/' + quote(package, safe='') + '/dist-tags'
                tag_status, _, headers = request(tags, token)
                assert tag_status == 404 and headers.get('Location') is None
                return status, head_status

            bare = label + '-unscoped'
            publish(personal, '5.0.0', bare)
            status, head_status = forwarding_status(bare)
            assert (status, head_status) == forwarding_status(label + '-missing')
            absent_scope = f'@{label}-absent/widget.v2+test'
            scoped_status, scoped_head_status = forwarding_status(absent_scope)
            assert (scoped_status, scoped_head_status) == forwarding_status(absent_scope, '@/')
            return {'top_level_scope_ignores_newer_package_in_same_named_subgroup': True,
                    'newest_project_selection_and_private_permissions': True,
                    'private_personal_namespace_installs_only_for_authorized_user': True,
                    'tarball_urls_point_to_the_selected_project': True,
                    'instance_dist_tags_use_selected_project_and_enforce_roles': True,
                    'official_runner_installed_with_instance_and_project_job_token_credentials': bool(args.runner),
                    'unscoped_instance_response': status,
                    'unscoped_instance_head_response': head_status,
                    'unscoped_dist_tags_do_not_forward': True,
                    'unscoped_lookup_omits_query_and_credentials_from_the_destination': True,
                    'absent_scope_instance_response': scoped_status,
                    'absent_scope_instance_head_response': scoped_head_status,
                    'absent_scope_dist_tags_do_not_forward': True,
                    'existing_private_scope_denials_without_redirect': private_denial,
                    'archived_project_denies_instance_tag_mutations': True if not args.base else None}

    return {'numeric_and_encoded_group_addresses': True,
            'newest_publication_selects_one_project_including_subgroups': True,
            'unauthorized_private_selection_does_not_fall_back_to_public_project': True,
            'project_member_can_read_private_subgroup_registry': True,
            'tarballs_use_selected_project_endpoint': True,
            'group_tags_use_selected_project_and_enforce_roles': True,
            'official_runner_installed_with_group_and_project_job_token_credentials': bool(args.runner),
            'archived_project_denies_group_tag_mutations': True if not args.base else None}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with owner and peer credentials')
    parser.add_argument('--npm', default='npm')
    parser.add_argument('--runner', type=Path)
    parser.add_argument('--instance', action='store_true', help='Run the instance scope and collision cases')
    parser.add_argument('--forwarding-disabled', action='store_true', help='Check the disabled instance forwarding policy')
    for field in ('upstream', 'output'):
        parser.add_argument('--' + field, type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with TemporaryDirectory(prefix='npm-group-registry-') as temporary:
        root = Path(temporary)
        env = os.environ.copy()
        if args.forwarding_disabled and not args.base:
            env['FORGE_NPM_PACKAGE_REQUESTS_FORWARDING'] = 'false'
        with server(root, env, args.base) as (base, username, token):
            result = exercise(root, env, base, username, token, args)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
