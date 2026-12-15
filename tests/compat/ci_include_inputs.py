"""Compare typed, nested, and child-pipeline include inputs with stock CE."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import time
from urllib.parse import urlencode
from uuid import uuid4

from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

MARKER = b'include-input-runner-verified'


def exercise(root, env, base, actor, token, runner, conditional):
    label = 'include-inputs-' + uuid4().hex[:8]
    ref = label + '-topic'

    def call(path, method='GET', data=None, expected=200):
        status, body = api(base, token, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    def project(suffix, stack):
        value = call('/projects', 'POST', {
            'name': label + suffix, 'visibility': 'private', 'initialize_with_readme': True,
            'default_branch': 'main', 'auto_devops_enabled': False,
        }, 201)
        scope = f"/projects/{value['id']}"
        stack.callback(call, scope, 'DELETE', expected=202)
        return scope, value

    def publish(work, entry, ref, *, skip=False):
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=Input QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'Parameterized CI fixture', cwd=work)
        push_options = ('-o', 'ci.skip') if skip else ()
        smoke.git(env, 'push', *push_options, base + '/' + entry['path_with_namespace'] + '.git',
                  f'HEAD:refs/heads/{ref}', credentials=smoke.auth(actor, token), cwd=work)
        return git(work, 'rev-parse', 'HEAD')

    def wait(query, description):
        until = time.monotonic() + 35
        while time.monotonic() < until:
            if result := query():
                return result
            time.sleep(.25)
        raise AssertionError(description)

    with ExitStack() as cleanup:
        _, library = project('-library', cleanup)
        scope, consumer = project('-consumer', cleanup)
        lib, work = root / 'external', root / 'consumer'
        smoke.git(env, 'init', '-b', ref, lib)
        smoke.git(env, 'init', '-b', ref, work)
        wrapper = """
spec:
  inputs:
    label:
      regex: '^[a-z]+$'
    target:
      options: [staging, production]
    stage:
      default: test
    count:
      type: number
      default: 2
    soft:
      type: boolean
      default: false
    dependencies:
      type: array
      default: [setup]
---
include:
  - local: leaf.yml
    inputs:
      label: '$[[ inputs.label ]]'
      count: '$[[ inputs.count ]]'
'$[[ inputs.label ]]-outer':
  stage: '$[[ inputs.stage ]]'
  allow_failure: '$[[ inputs.soft ]]'
  needs: [seed, '$[[ inputs.dependencies ]]']
  script:
    - 'echo declared:$[[ inputs.label ]]:$[[ inputs.count ]]:$[[ inputs.target ]]'
    - echo include-input-runner-verified
"""
        if conditional:
            wrapper = wrapper.replace('      options: [staging, production]', """\
      rules:
        - if: $[[ inputs.label ]] == 'alpha'
          options: [staging]
          default: staging
        - options: [production]
          default: production""")
        (lib / 'wrapper.yml').write_text(wrapper)
        (lib / 'leaf.yml').write_text("""
spec:
  inputs:
    label:
    count:
      type: number
---
'$[[ inputs.label ]]-leaf':
  script:
    - 'echo forwarded:$[[ inputs.label ]]:$[[ inputs.count ]]'
    - echo include-input-runner-verified
""")
        pinned = publish(lib, library, ref)
        (work / 'local.yml').write_text("""
spec:
  inputs:
    message:
      default: use-default
---
local-job:
  script:
    - 'echo local:$[[ inputs.message ]]'
    - echo include-input-runner-verified
""")
        (work / 'plain.yml').write_text('plain:\n  script: echo plain\n')
        (work / 'child.yml').write_text(f"""
spec:
  inputs:
    message:
---
'$[[ inputs.message ]]-child':
  tags: [{label}-child]
  script:
    - test "$CI_PIPELINE_SOURCE" = parent_pipeline
    - 'echo child:$[[ inputs.message ]]'
    - echo include-input-runner-verified
""")
        external = {'project': library['path_with_namespace'], 'ref': pinned, 'file': '/wrapper.yml'}
        alpha = external | {'inputs': {'label': 'alpha', 'soft': True}}
        if not conditional:
            alpha['inputs']['target'] = 'staging'
        beta = external | {'inputs': {'label': 'beta', 'target': 'production', 'count': '3',
                                      'dependencies': ['setup'], 'soft': False}}
        config = {
            'default': {'tags': [label]},
            'include': [alpha, beta, {'local': 'local.yml', 'inputs': {'message': 'from-caller'}}],
            'seed': {'stage': 'build', 'script': 'echo ' + MARKER.decode()},
            'setup': {'stage': 'build', 'script': 'echo ' + MARKER.decode()},
            'downstream': {'stage': 'deploy', 'trigger': {
                'include': [{'local': 'child.yml', 'inputs': {'message': 'parameterized'}}],
            }},
        }
        (work / '.gitlab-ci.yml').write_text(json.dumps(config))
        sha = publish(work, consumer, ref)

        def query(source):
            return call(scope + '/pipelines?' + urlencode({'ref': ref, 'source': source}))

        def lint(payload):
            return call(scope + '/ci/lint', 'POST', {
                'content': json.dumps(payload), 'ref': ref, 'dry_run': True, 'include_jobs': True,
            })

        parent, = wait(lambda: query('push'), 'expected a push pipeline')
        assert parent['sha'] == sha and parent['status'] != 'failed', parent['status']
        defined = {
            'alpha-outer': 'declared:alpha:2:staging', 'alpha-leaf': 'forwarded:alpha:2',
            'beta-outer': 'declared:beta:3:production', 'beta-leaf': 'forwarded:beta:3',
            'local-job': 'local:from-caller',
        }
        expected = {'setup', 'seed'} | defined.keys()
        result = lint(config)
        assert result['valid'], result['errors']
        compiled = {job['name']: job for job in result['jobs']}
        assert expected == compiled.keys() - {'downstream'}, compiled.keys()
        for name, command in defined.items():
            assert 'echo ' + command in compiled[name]['script'], compiled[name]['script']
        assert compiled['alpha-outer']['allow_failure'] is True
        assert compiled['beta-outer']['allow_failure'] is False
        assert compiled['alpha-outer']['stage'] == compiled['beta-outer']['stage'] == 'test'
        entries = result['includes']
        assert sum(entry['type'] == 'file' and entry['location'].lstrip('/') == 'wrapper.yml'
                   for entry in entries) == 2, entries
        assert sum(entry['type'] == 'local' and entry['location'].lstrip('/') == 'leaf.yml'
                   and entry['context_sha'] == pinned for entry in entries) == 2, entries

        assert run_job(root, env, base, token, consumer['id'], ref, label, runner, expected,
                       trace_marker=MARKER, pipeline_source='push')
        parent_path = scope + f"/pipelines/{parent['id']}"
        bridge, = wait(lambda: [job for job in call(parent_path + '/bridges')
                               if job['downstream_pipeline']], 'no parameterized downstream pipeline')
        child = bridge['downstream_pipeline']
        assert child['source'] == 'parent_pipeline' and child['sha'] == sha
        assert run_job(root, env, base, token, consumer['id'], ref, label + '-child', runner,
                       {'parameterized-child'}, trace_marker=MARKER, pipeline_source='parent_pipeline')

        invalid = [
            (external | {'inputs': {'target': 'staging'}}, 'required value has not been provided'),
            (external | {'inputs': alpha['inputs'] | {'unknown': 'x'}}, 'unknown input arguments'),
            (external | {'inputs': alpha['inputs'] | {'soft': 'incorrect'}}, 'not a boolean'),
            (external | {'inputs': alpha['inputs'] | {'count': 'incorrect'}}, 'not a number'),
            (external | {'inputs': alpha['inputs'] | {'label': '0invalid'}}, 'does not match'),
            (external | {'inputs': alpha['inputs'] | {'target': 'development'}}, 'allowed options'),
            ({'local': 'plain.yml', 'inputs': {'unused': 0}}, 'not defined in the `spec` section'),
        ]
        for declaration, reason in invalid:
            result = lint({'include': [declaration]})
            assert not result['valid'] and not result['jobs'], result
            assert any(reason in message for message in result['errors']), result['errors']
        report = {
            'local_and_private_project_inputs_match': True,
            'repeated_includes_have_independent_parameters': True,
            'nested_interpolation_and_typed_defaults_match': True,
            'boolean_whole_node_number_string_and_array_splicing_match': True,
            'rejects_seven_invalid_input_configurations': True,
            'official_runner_parent_jobs': len(expected),
            'official_runner_runs_static_child_with_inputs': True,
        }
        if conditional:
            # production is a declared option, but alpha only activates staging.
            inactive = alpha | {'inputs': alpha['inputs'] | {'target': 'production'}}
            bad_config = config | {'include': [inactive, *config['include'][1:]]}
            result = lint(bad_config)
            assert not result['valid'] and not result['jobs'], result
            assert any('list of allowed options' in message for message in result['errors']), result['errors']
            (work / '.gitlab-ci.yml').write_text(json.dumps(bad_config))
            bad_ref = ref + '-bad'
            publish(work, consumer, bad_ref, skip=True)
            branch = scope + '/repository/branches/' + bad_ref
            wait(lambda: api(base, token, branch)[0] == 200, 'invalid fixture ref visible')
            call(scope + '/pipeline', 'POST', {'ref': bad_ref}, 400)
            assert call(scope + '/pipelines?' + urlencode({'ref': bad_ref, 'source': 'api'})) == []
            report['conditional_default_and_explicit_option_match_ci_lint_and_runner'] = True
            report['inactive_conditional_option_is_rejected_without_api_pipeline'] = True
        return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable CE with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', required=True, type=Path)
    parser.add_argument('--runner', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--conditional', action='store_true', help='Use conditional options in the private include')
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-include-inputs-') as (root, env, base, actor, token):
        result = exercise(root, env, base, actor, token, args.runner.resolve(), args.conditional)
    args.output.write_text(json.dumps(result, indent=2) + '\n')
    print('PASS: typed include inputs, child pipeline, and official Runner')
