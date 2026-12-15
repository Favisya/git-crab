"""Compare project include diagnostics without starting a pipeline."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from uuid import uuid4

from run import PIN, api, git, disposable_server, smoke

ABSENT_BRANCH = 'unpublished-include-ref'
ABSENT_SHA = '0123456789abcdef0123456789abcdef01234567'
MASKED_VALUE = 'synthetic-masked-include-ref'
DENIED = ('Project `<template>` not found or access denied! '
          'Make sure any includes in the pipeline configuration are correctly defined.')


def exercise(args, env, base, token):
    suffix = uuid4().hex[:8]
    peer = env['QA_PEER_TOKEN'] if args.base else smoke.run(
        smoke.BINARY, 'create-user', 'include-ref-peer', env=env
    ).stdout.decode().strip()

    def call(path, method='GET', payload=None, expected=200, credential=token):
        code, result = api(base, credential, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    with ExitStack() as cleanup:
        def project(role):
            item = call('/projects', 'POST', {'name': f'include-ref-{role}-{suffix}',
                        'visibility': 'private', 'initialize_with_readme': True,
                        'default_branch': 'main', 'auto_devops_enabled': False}, 201)
            path = f"/projects/{item['id']}"
            cleanup.callback(call, path, 'DELETE', expected=202)
            return item, path

        template, template_path = project('template')
        _, consumer_path = project('consumer')
        qualified_path = template['path_with_namespace']
        member = call('/user', credential=peer)
        call(consumer_path + '/members', 'POST', {'user_id': member['id'], 'access_level': 30}, 201)
        call(template_path, expected=404, credential=peer)
        call(consumer_path + '/variables', 'POST', {'key': 'FIXTURE_TEMPLATE_REF',
             'value': MASKED_VALUE, 'masked': True, 'raw': True}, 201)

        def lint(ref, credential=token):
            config = json.dumps({'include': [{'project': qualified_path, 'file': 'README.md.yml',
                                             'ref': ref}], 'check': {'script': 'echo fixture'}})
            payload = call(consumer_path + '/ci/lint', 'POST', {'content': config}, credential=credential)
            assert not payload['valid'] and payload['errors'], payload
            assert MASKED_VALUE not in json.dumps(payload), 'lint response exposes the masked ref'
            return [message.replace(qualified_path, '<template>') for message in payload['errors']]

        refs = (ABSENT_BRANCH, f'refs/heads/{ABSENT_BRANCH}', ABSENT_SHA)
        actual = {ref: lint(ref) for ref in refs}
        actual['no_template_access'] = lint(ABSENT_BRANCH, peer)
        expected = {ref: [f'Project `<template>` reference `{ref}` does not exist!'] for ref in refs}
        expected['no_template_access'] = [DENIED]
        lint('$FIXTURE_TEMPLATE_REF')
        observed = {'errors': actual, 'masked_value_absent_from_response': True}
        args.output.write_text(json.dumps(observed, indent=2) + '\n')
        assert actual == expected, (actual, expected)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable CE with QA_USERNAME, QA_TOKEN, and QA_PEER_TOKEN')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-project-include-missing-ref-') as (root, env, base, _, token):
        exercise(args, env, base, token)
    print('PASS: missing include refs, access checks, and masked refs in CI Lint')
