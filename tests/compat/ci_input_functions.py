"""Compare CI input functions using CE CI Lint and the official GitLab Runner."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import time
from uuid import uuid4

from ci_rules import run_job
from run import PIN, api, git, disposable_server, smoke

MARKER = b'input-functions-runner-verified'


def exercise(root, env, base, actor, token, runner):
    name = 'input-functions-' + uuid4().hex[:10]

    def call(path, method='GET', data=None, expected=200):
        status, body = api(base, token, path, method, data)
        assert status == expected, (method, path, status, expected)
        return body

    project = call('/projects', 'POST', {
        'name': name, 'visibility': 'private', 'initialize_with_readme': True,
        'default_branch': 'main', 'auto_devops_enabled': False,
    }, 201)
    scope = f"/projects/{project['id']}"
    with ExitStack() as cleanup:
        cleanup.callback(call, scope, 'DELETE', expected=202)
        work = root / 'fixture'
        smoke.git(env, 'init', '-b', name, work)
        inputs = {
            'slug': {'default': 'préflight'},
            'prerequisites': {'default': ' setup, , '},
            'phrase': {'default': 'fox [blue] & owl'},
            'limit': {'type': 'number', 'default': 9},
        }

        def yaml(config):
            return json.dumps({'spec': {'inputs': inputs}}, ensure_ascii=False) + '\n---\n' + json.dumps(config)

        config = {
            'default': {'tags': [name]},
            'setup': {'stage': 'build', 'script': ['echo ' + MARKER.decode()]},
            '$[[ inputs.slug | truncate(3, 6) ]]-job': {
                'needs': "$[[ inputs.prerequisites | split(',') ]]",
                'script': [
                    'set -- $[[ inputs.phrase | truncate(0, 40) | posix_escape ]]',
                    'test "$#" -eq 1',
                    """test "$1" = 'fox [blue] & owl'""",
                    'echo ' + MARKER.decode(),
                ],
            },
        }
        (work / '.gitlab-ci.yml').write_text(yaml(config))
        smoke.git(env, 'add', '.gitlab-ci.yml', cwd=work)
        smoke.git(env, '-c', 'user.name=Input QA', '-c', 'user.email=input@example.invalid',
                  'commit', '-m', 'CI interpolation function fixture [ci skip]', cwd=work)
        sha = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  f'HEAD:refs/heads/{name}', cwd=work, credentials=smoke.auth(actor, token))
        deadline = time.monotonic() + 20
        while True:
            status, branch = api(base, token, scope + '/repository/branches/' + name)
            if status == 200:
                assert branch['commit']['id'] == sha
                break
            assert status == 404 and time.monotonic() < deadline
            time.sleep(.25)

        def lint(content):
            return call(scope + '/ci/lint', 'POST', {
                'content': content, 'ref': name, 'include_jobs': True,
            })

        compiled = lint(yaml(config))
        assert compiled['valid'] and not compiled['errors'], compiled['errors']
        jobs = {job['name']: job for job in compiled['jobs']}
        assert set(jobs) == {'setup', 'flight-job'}, set(jobs)
        assert [entry['name'] for entry in jobs['flight-job']['needs']] == ['setup']
        assert jobs['flight-job']['script'][0] == r'set -- fox\ \[blue\]\ \&\ owl'
        invalid = [
            ("inputs.prerequisites | split('')", 'separator cannot be empty'),
            ("inputs.prerequisites | split(',') | truncate(0,1)", 'must be the last function'),
            ('inputs.limit | truncate(0,1)', 'can only be used with string inputs'),
            ('inputs.phrase | replace', 'no function matching'),
            ('inputs.phrase | truncate(0,1) | posix_escape | posix_escape | posix_escape',
             'too many functions in interpolation block'),
        ]
        for expression, reason in invalid:
            candidate = yaml({'check': {'script': f'echo $[[ {expression} ]]'}})
            result = lint(candidate)
            assert not result['valid'] and any(reason in message for message in result['errors']), result

        pipeline = call(scope + '/pipeline', 'POST', {'ref': name}, 201)
        assert pipeline['sha'] == sha and pipeline['source'] == 'api'
        assert run_job(root, env, base, token, project['id'], name, name, runner,
                       {'setup', 'flight-job'}, trace_marker=MARKER, pipeline_source='api')
    return {
        'lint_matches_unicode_truncation_typed_split_and_posix_escape': True,
        'invalid_interpolation_function_chains_rejected': len(invalid),
        'runner_executes_the_escaped_argument_and_the_split_dependency': True,
        'successful_runner_jobs': 2,
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE, with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', required=True, type=Path)
    parser.add_argument('--runner', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-input-functions-') as (root, env, base, actor, token):
        report = exercise(root, env, base, actor, token, args.runner.resolve())
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: CE interpolation functions, CI Lint and official Runner')
