"""Query the Run pipeline form's input definitions with the unchanged CE document."""
import argparse
import json
import os
from pathlib import Path
import tempfile
from urllib.request import Request, urlopen
from uuid import uuid4

from ci_deployments import wait_for
from ci_pipeline_inputs import request
from run import PIN, git, server, smoke

DOCUMENT = Path('app/assets/javascripts/ci/common/pipeline_inputs/graphql/queries/'
                'pipeline_creation_inputs.query.graphql')
CONTENT = """\
spec:
  inputs:
    environment:
      description: Select an environment
      options: [development, production]
      default: development
    rollout:
      type: boolean
      default: false
    size:
      rules:
        - if: $[[ inputs.environment ]] == 'production' && ($[[ inputs.rollout ]] != false || $[[ inputs.rollout ]] == 'manual')
          options: [large, xlarge]
          default: large
        - if: '!$[[ inputs.rollout ]]'
          default: small
        - if: '$[[ inputs.rollout ]] == !"manual"'
          default: medium
        - options: [small, medium]
          default: small
    ticket:
      regex: '^OPS-[0-9]+$'
---
job:
  script: echo preview
"""


def exercise(root, env, base, actor, token, query):
    label = 'conditional-input-query-' + uuid4().hex[:8]

    def call(path, method='GET', payload=None, expected=200):
        code, body = request(base, token, path, method, payload)
        assert code == expected, (method, path, code, expected, body[:400])
        return json.loads(body) if body else None

    project = call('/projects', 'POST', {
        'name': label, 'visibility': 'private', 'default_branch': 'main',
        'initialize_with_readme': True, 'auto_devops_enabled': False,
    }, 201)
    scope = f"/projects/{project['id']}"
    try:
        work = root / 'fixture'
        smoke.git(env, 'init', '-b', 'main', work)
        (work / '.gitlab-ci.yml').write_text(CONTENT)
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=CI Input QA', '-c', 'user.email=ci-input@example.invalid',
                  'commit', '-m', 'Conditional input query fixture [ci skip]', cwd=work)
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  'HEAD:refs/heads/preview', 'HEAD:refs/tags/v1',
                  cwd=work, credentials=smoke.auth(actor, token))
        wait_for(lambda: request(base, token, scope + '/repository/branches/preview')[0] == 200,
                 'pushed branch')

        def graphql(ref):
            variables = {'fullPath': project['path_with_namespace'], 'ref': ref}
            req = Request(base + '/api/graphql', method='POST', headers={
                'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json',
            }, data=json.dumps({'query': query, 'variables': variables}).encode())
            with urlopen(req, timeout=25) as response:
                return json.load(response)

        def definition(ref):
            result = graphql(ref)
            assert not result.get('errors'), result
            value = result['data']['project']
            assert value['id'] == f"gid://gitlab/Project/{project['id']}", value
            return value['ciPipelineCreationInputs']

        def ready(ref):
            snapshot = []

            def poll():
                row = definition(ref)
                if row is not None:
                    snapshot.append(row)
                return bool(snapshot)

            wait_for(poll, 'pipeline input definitions')
            return snapshot[0]

        branch = ready('preview')
        assert ready('v1') == branch and ready('main') == [], branch
        assert [entry['name'] for entry in branch] == ['environment', 'rollout', 'size', 'ticket']
        environment, rollout, size, ticket = branch
        assert environment['default'] == 'development' and environment['rules'] is None
        assert rollout['type'] == 'BOOLEAN' and rollout['default'] is False
        assert not size['required'] and size['options'] is None and size['default'] is None
        assert ticket['required'] and ticket['regex'] == '^OPS-[0-9]+$'

        primary, negated, comparison_with_negation, fallback = size['rules']
        assert primary['options'] == ['large', 'xlarge'] and primary['default'] == 'large'
        tree = primary['conditionTree']
        assert tree['operator'] == 'AND' and tree['children'][1]['operator'] == 'OR', tree
        assert tree['children'][0]['field'] == 'environment', tree
        comparison = tree['children'][1]['children'][0]
        assert comparison == {'operator': 'not_equals', 'field': 'rollout', 'value': False}, tree
        assert negated == {'conditionTree': None, 'options': None, 'default': 'small'}
        assert comparison_with_negation['conditionTree'] == {
            'operator': 'equals', 'field': 'rollout', 'value': None, 'children': None,
        }
        assert fallback == {'conditionTree': None, 'options': ['small', 'medium'], 'default': 'small'}
        assert graphql('absent').get('errors'), 'missing ref was not reported'
        return {'upstream': PIN, 'input_query': branch, 'tag_matches': True,
                'no_config_returns_empty_list': True, 'missing_ref_errors': True}
    finally:
        call(scope, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    assert git(args.upstream, 'diff', 'HEAD', '--', str(DOCUMENT)) == ''
    env = os.environ.copy()
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        with server(root, env, args.base) as (base, actor, token):
            result = exercise(root, env, base, actor, token, (args.upstream / DOCUMENT).read_text())
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
