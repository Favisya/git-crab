"""Compare GitLab's delayed CI job transitions with the standalone Forge worker."""

import argparse
from contextlib import ExitStack
from datetime import datetime
import json
from pathlib import Path
import time
from uuid import uuid4

from ci_deployments import wait_for
from run import PIN, api, disposable_server, smoke
from runner_execution import claim_job


QUERY = '''query($path: ID!, $iid: ID!) { project(fullPath: $path) { pipeline(iid: $iid) {
  status detailedStatus { text label group }
  jobs { nodes { id name status scheduled scheduledAt playable
    detailedStatus { label action { icon title path } }
  } }
} } }'''
UNSCHEDULE = '''mutation($id: CiBuildID!) { jobUnschedule(input: { id: $id }) {
  job { id status scheduled scheduledAt playable } errors
} }'''
PLAY = '''mutation($id: CiProcessableID!) { jobPlay(input: { id: $id }) {
  job { id status scheduled scheduledAt } errors
} }'''

PREVIOUS_STAGE_DELAY = 1200
FAST_DELAY = 12


def exercise(base, token):
    tag = 'delayed-qa-' + uuid4().hex[:8]

    def call(path, method='GET', payload=None, expected=200):
        status, result = api(base, token, path, method, payload)
        assert status == expected, (method, path, status, expected)
        return result

    def graphql(query, variables):
        status, raw = smoke.api(base, '/api/graphql', 'Bearer ' + token, 'POST', {
            'query': query, 'variables': variables,
        })
        assert status == 200, status
        result = json.loads(raw)
        assert not result.get('errors'), result.get('errors')
        return result['data']

    with ExitStack() as cleanup:
        project = call('/projects', 'POST', {
            'name': tag, 'initialize_with_readme': True, 'visibility': 'private',
            'default_branch': 'main', 'auto_devops_enabled': False,
        }, 201)
        scope = f'/projects/{project["id"]}'
        cleanup.callback(call, scope, 'DELETE', expected=202)
        results = {'lint': {}}
        cases = {
            'job_delayed': ('when: delayed, start_in: 1h30m', 'delayed', []),
            'numeric_string': ('when: delayed, start_in: "10"', 'delayed', []),
            'fractional': ('when: delayed, start_in: 0.5 seconds', 'delayed', []),
            'limit': ('when: delayed, start_in: 1 week', 'delayed', []),
            'over_limit': ('when: delayed, start_in: 1 week 1 second', None, [
                'jobs:test start in should not exceed the limit',
            ]),
            'unquoted_number': ('when: delayed, start_in: 10', None, [
                'jobs:test start in should be a duration', 'jobs:test start in should not exceed the limit',
            ]),
            'missing': ('when: delayed', None, [
                'jobs:test start in should be a duration', 'jobs:test start in should not exceed the limit',
            ]),
            'positive_only': ('when: delayed, start_in: 0 seconds', None, [
                'jobs:test start in should be a duration', 'jobs:test start in should not exceed the limit',
            ]),
            'nondelayed': ('start_in: 1 minute', None, ['jobs:test start in must be blank']),
            'job_with_rules': ('when: delayed, start_in: 1 minute, rules: [{when: on_success}]', None, [
                'jobs:test config key may not be used with `rules`: start_in', 'jobs:test start in must be blank',
            ]),
            'rule_delay': ('rules: [{when: delayed, start_in: 1 minute}]', 'on_success', []),
            'rule_missing': ('rules: [{when: delayed}]', None, [
                "jobs:test:rules:rule start in can't be blank", 'jobs:test:rules:rule start in should be a duration',
                'jobs:test:rules:rule start in should not exceed the limit',
            ]),
            'rule_nondelayed': ('rules: [{when: on_success, start_in: 1 minute}]', None, [
                'jobs:test:rules:rule config contains disallowed keys: start_in',
            ]),
        }
        for name, (entry, when, errors) in cases.items():
            response = call(scope + '/ci/lint', 'POST', {'content': 'test: {script: echo ok, ' + entry + '}',
                                                          'include_jobs': True})
            assert response['valid'] == (not errors) and response['errors'] == errors, (name, response['errors'])
            observed = response['jobs'][0]['when'] if response['jobs'] else None
            assert observed == when, (name, observed, when)
            results['lint'][name] = {'when': observed, 'errors': errors}

        def seed(branch, config):
            commit = call(scope + '/repository/commits', 'POST', {
                'branch': branch, 'start_branch': 'main', 'commit_message': 'Check ' + branch,
                'actions': [{'action': 'create', 'file_path': '.gitlab-ci.yml',
                             'content': f'default: {{tags: [{tag}]}}\n' + config}],
            }, 201)
            return wait_for(lambda: call(scope + '/pipelines?sha=' + commit['id']), 'no push pipeline')[0]

        pipeline = seed('delayed-graph', f'''stages: [build, test, after]
approval: {{stage: build, script: echo approve, when: manual, allow_failure: false}}
timer: {{stage: build, script: echo after-timer, rules: [{{when: delayed, start_in: {FAST_DELAY} seconds}}]}}
later: {{stage: test, script: echo later, when: delayed, start_in: {PREVIOUS_STAGE_DELAY} seconds}}
dag: {{stage: test, script: echo dag, needs: [], when: delayed, start_in: 20 minutes}}
dependent: {{stage: after, script: echo dependent, needs: [timer]}}
''')
        path = f'{scope}/pipelines/{pipeline["id"]}'

        def state():
            return {job['name']: job for job in call(path + '/jobs')}

        def statuses():
            return {name: job['status'] for name, job in state().items()}

        def graph():
            result = graphql(QUERY, {'path': project['path_with_namespace'], 'iid': str(pipeline['iid'])})
            return result['project']['pipeline']

        def graph_jobs():
            return {job['name']: job for job in graph()['jobs']['nodes']}

        initial = {'approval': 'manual', 'timer': 'scheduled', 'later': 'created',
                   'dag': 'scheduled', 'dependent': 'created'}
        wait_for(lambda: statuses() == initial, 'the stage or DAG timer failed to start')
        rows = graph_jobs()
        assert rows['timer']['scheduled'] and rows['timer']['scheduledAt'] and rows['timer']['playable'], rows['timer']
        action = rows['timer']['detailedStatus']['action']
        assert action['icon'] == 'time-out' and action['title'] == 'Unschedule' and action['path'].endswith('/unschedule')
        assert rows['dag']['scheduled'] and not rows['later']['scheduled'] and rows['later']['scheduledAt'] is None
        results['initial_jobs'] = initial

        dag = rows['dag']
        result = graphql(UNSCHEDULE, {'id': dag['id']})['jobUnschedule']
        assert result == {'job': {'id': dag['id'], 'status': 'MANUAL', 'scheduled': False,
                                  'scheduledAt': None, 'playable': True}, 'errors': []}, result
        assert state()['dag']['status'] == 'manual'
        assert graph_jobs()['dag']['detailedStatus']['action']['icon'] == 'play'
        results['unschedule'] = 'manual'

        runner = call('/user/runners', 'POST', {
            'runner_type': 'project_type', 'project_id': project['id'],
            'tag_list': [tag], 'run_untagged': False,
        }, 201)
        cleanup.callback(call, f'/runners/{runner["id"]}', 'DELETE', expected=204)
        manager = 's_' + uuid4().hex[:12]

        def finish(name):
            job = claim_job(base, runner['token'], manager)
            assert job['job_info']['name'] == name, (job['job_info']['name'], name)
            status, _ = smoke.api(base, f'/api/v4/jobs/{job["id"]}', None, 'PUT', {
                'token': job['token'], 'state': 'success',
            })
            assert status in (200, 201, 202), status
            wait_for(lambda: state()[name]['status'] == 'success', f'{name} did not finish')

        wait_for(lambda: statuses()['timer'] == 'pending', 'timer did not expire', timeout=55)
        assert not graph_jobs()['timer']['scheduled']
        finish('timer')
        finish('dependent')
        assert statuses()['later'] == 'created' and statuses()['approval'] == 'manual'
        results['due'] = 'pending'

        def job_action(name, action, expected=200):
            return call(f'{scope}/jobs/{state()[name]["id"]}/{action}', 'POST', expected=expected)

        played = graphql(PLAY, {'id': dag['id']})['jobPlay']
        assert played == {'job': {'id': dag['id'], 'status': 'PENDING', 'scheduled': False,
                                  'scheduledAt': None}, 'errors': []}, played
        finish('dag')
        assert job_action('approval', 'play')['status'] == 'pending'
        finish('approval')
        wait_for(lambda: statuses()['later'] == 'scheduled', 'later stage timer did not start')
        assert call(path)['status'] == 'scheduled'
        info = graph()
        assert info['status'] == 'SCHEDULED'
        assert info['detailedStatus'] == {'text': 'Delayed', 'label': 'waiting for delayed job', 'group': 'scheduled'}
        deadline = datetime.fromisoformat(graph_jobs()['later']['scheduledAt']).timestamp()
        assert PREVIOUS_STAGE_DELAY - 30 <= deadline - time.time() <= PREVIOUS_STAGE_DELAY + 5
        assert job_action('later', 'play')['status'] == 'pending'
        assert job_action('later', 'cancel', 201)['status'] == 'canceled'
        old = state()['later']['id']
        new = job_action('later', 'retry', 201)
        assert new['id'] != old and new['status'] == 'pending'
        finish('later')
        wait_for(lambda: call(path)['status'] == 'success', 'pipeline did not settle')
        results.update({'stage_timer': True, 'play_after_unschedule': 'pending', 'play_scheduled': 'pending', 'cancel': 'canceled',
                        'retry': 'pending', 'final_pipeline': 'success'})
        return results


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    with disposable_server(args.base, prefix='ci-delayed-') as (_, _, base, _, token):
        evidence = {'upstream': PIN, 'results': exercise(base, token)}
    args.output.write_text(json.dumps(evidence, indent=2) + '\n')
