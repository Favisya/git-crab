"""Compare the REST lifecycle of environments without deployments on disposable projects."""
import argparse
import json
import math
from pathlib import Path
from statistics import median
import subprocess
from time import perf_counter
from urllib.error import HTTPError
from urllib.parse import quote, urlencode
from urllib.request import Request, urlopen
from uuid import uuid4

from run import HERE, PIN, git, disposable_server, smoke

SCHEMAS = 'spec/fixtures/api/schemas'
CONTRACTS = 'public_api/v4/'


def latency_ms(call, count):
    for _ in range(5):
        call()
    timings = []
    for _ in range(count):
        started = perf_counter()
        call()
        timings.append((perf_counter() - started) * 1_000)
    timings.sort()
    return {'p50': round(median(timings), 2), 'p95': round(timings[math.ceil(count * .95) - 1], 2)}


def exercise(root, env, base, token, args):
    peer = (env['QA_PEER_TOKEN'] if args.base else
            smoke.run(smoke.BINARY, 'create-user', 'environment-peer', env=env).stdout.decode().strip())
    contracts = []

    def call(path, method='GET', data=None, expected=200, actor=token, schema=None):
        headers = {'Content-Type': 'application/json'}
        if actor is not None:
            headers['PRIVATE-TOKEN'] = actor
        request = Request(base + '/api/v4' + path, method=method, headers=headers,
                          data=json.dumps(data).encode() if data is not None else None)
        try:
            with urlopen(request, timeout=30) as response:
                status, pagination, raw = response.status, response.headers, response.read()
        except HTTPError as error:
            status, pagination, raw = error.code, error.headers, error.read()
        assert status == expected, (method, path, status, expected, raw[:600])
        body = json.loads(raw) if raw else None
        if schema:
            contracts.append({'route': path, 'schema': CONTRACTS + schema + '.json',
                              'http': status, 'expected_http': expected,
                              'allow_empty': schema == 'environments', 'body': body})
        return body, pagination

    label = 'environment-lifecycle-' + uuid4().hex[:9]
    project, _ = call('/projects', 'POST', {
        'name': label, 'visibility': 'private', 'initialize_with_readme': True,
    }, 201)
    scope = f"/projects/{project['id']}"
    environments = scope + '/environments'
    outsider, _ = call('/user', actor=peer)
    member = f"{scope}/members/{outsider['id']}"

    def set_role(level, first=False):
        changes = {'access_level': level}
        if first:
            changes['user_id'] = outsider['id']
        call(scope + '/members' if first else member, 'POST' if first else 'PUT',
             changes, 201 if first else 200)

    def list_names(**query):
        values, headers = call(environments + '?' + urlencode(query), schema='environments')
        return [row['name'] for row in values], headers

    try:
        call(environments, actor=None, expected=401)
        call(environments, actor=peer, expected=404)
        assert list_names()[0] == []
        set_role(10, first=True)
        call(environments, actor=peer, expected=403)
        set_role(20)
        call(environments, actor=peer)
        call(environments, 'POST', {'name': 'blocked'}, actor=peer, expected=403)
        set_role(30)
        create_path = '/projects/' + quote(project['path_with_namespace'], safe='') + '/environments'
        production, _ = call(create_path, 'POST', {
            'name': 'Production', 'description': 'Original', 'external_url': '/service',
        }, 201, actor=peer, schema='environment')
        assert production['project']['id'] == project['id']
        assert [production[key] for key in ('slug', 'tier', 'state', 'auto_stop_setting')] == [
            'production-iis43c', 'production', 'available', 'always',
        ]
        review, _ = call(environments, 'POST', {
            'name': 'review/my_app', 'auto_stop_setting': 'with_action',
        }, 201, schema='environment')
        assert review['tier'] == 'development'
        assert review['slug'].startswith('review-my-app-') and len(review['slug']) == 20
        assert review['auto_stop_setting'] == 'with_action'
        prod_path = environments + f"/{production['id']}"
        review_path = environments + f"/{review['id']}"
        for payload in ({}, {'name': 'Production'}, {'name': '/review'},
                        {'name': 'custom-slug', 'slug': 'forced'},
                        {'name': 'custom-tier', 'tier': 'invalid'},
                        {'name': 'unsafe-url', 'external_url': 'javascript:alert(1)'}):
            call(environments, 'POST', payload, expected=400)
        call(environments + '?search=pr', expected=400)
        call(environments + '?name=Production&search=production', expected=400)
        call(environments + '?states=invalid', expected=400)
        assert list_names(name='Production')[0] == ['Production']
        assert list_names(name='production')[0] == []
        assert list_names(search='PRO')[0] == ['Production']
        assert list_names(search='my_')[0] == ['review/my_app']
        assert list_names(search='my%')[0] == []
        names, headers = list_names(per_page=1)
        assert names == ['Production'] and headers['X-Next-Page'] == '2'
        assert list_names(per_page=1, page=2)[0] == ['review/my_app']
        assert list_names(states='stopped')[0] == []
        details, _ = call(prod_path, schema='environment')
        assert details['last_deployment'] is None and 'project' not in details
        measurements = {}
        if args.samples:
            measurements = {
                'samples_per_endpoint': args.samples, 'warmups_per_endpoint': 5,
                'list_two_environments_ms': latency_ms(lambda: call(environments), args.samples),
                'detail_without_deployment_ms': latency_ms(lambda: call(prod_path), args.samples),
            }
        call(prod_path, 'DELETE', expected=403, actor=peer)
        call(prod_path + '/stop?force=maybe', 'POST', expected=400)
        call(prod_path, 'PUT', {'slug': 'forced'}, expected=400)
        changed, _ = call(prod_path, 'PUT', {
            'name': 'ignored', 'description': 'Updated', 'external_url': 'https://example.invalid',
            'tier': 'testing', 'auto_stop_setting': 'with_action',
        }, actor=peer, schema='environment')
        assert [changed[key] for key in ('name', 'description', 'external_url', 'tier', 'auto_stop_setting')] == [
            'Production', 'Updated', 'https://example.invalid', 'testing', 'with_action',
        ]
        cleared, _ = call(prod_path, 'PUT', {'description': None, 'external_url': None}, schema='environment')
        assert cleared['description'] is None and cleared['external_url'] is None
        assert cleared['tier'] == 'testing'
        set_role(20)
        call(prod_path + '/stop', 'POST', actor=peer, expected=403)
        call(prod_path, 'PUT', {'description': 'blocked'}, actor=peer, expected=403)
        set_role(30)
        call(prod_path + '/stop', 'POST', actor=peer, expected=400)
        assert call(prod_path)[0]['state'] == 'available'
        stopped, _ = call(prod_path + '/stop?force=true', 'POST', actor=peer, schema='environment')
        assert stopped['state'] == 'stopped' and stopped['auto_stop_at'] is None
        again, _ = call(prod_path + '/stop?force=true', 'POST', actor=peer, schema='environment')
        assert again['state'] == 'stopped' and again['updated_at'] == stopped['updated_at']
        assert list_names(states='stopped')[0] == ['Production']
        assert list_names(states='available')[0] == ['review/my_app']
        call(prod_path, 'DELETE', expected=204, actor=peer)
        call(prod_path, expected=404)
        call(prod_path, 'DELETE', expected=404)
        call(review_path, schema='environment')
        call(review_path, 'PUT', {'auto_stop_setting': 'always'}, schema='environment')
        assert call(review_path + '/stop', 'POST', schema='environment')[0]['state'] == 'stopped'
        set_role(10)
        for visibility in ('public', 'internal'):
            call(scope, 'PUT', {'visibility': visibility})
            call(environments, actor=peer)
            call(scope + '/deployments', actor=peer)
        call(scope, 'PUT', {'visibility': 'private'})
        call(environments, actor=peer, expected=403)
        call(scope + '/deployments', actor=peer, expected=403)
        checks = subprocess.run([env.get('RUBY', 'ruby'), HERE / 'schemas.rb', args.upstream / SCHEMAS],
                                input=json.dumps(contracts), text=True, check=True, stdout=subprocess.PIPE)
        errors = [case for case in json.loads(checks.stdout) if case['errors']]
        assert not errors, errors
        report = {
            'contract_responses': len(contracts), 'upstream_schemas_unchanged': True,
            'private_reporter_developer_permissions_match': True,
            'direct_guest': 'denied_environment_read',
            'guest_can_read_public_and_internal_environments_and_deployments': True,
            'slug_tier_partial_update_and_filters_match': True,
            'stop_and_delete_without_deployments_match': True,
        }
        if measurements:
            report['latency'] = measurements
        return report
    finally:
        if args.base:
            call(scope, 'DELETE', expected=202)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--samples', type=int, default=0,
                        help='measure serial loopback requests per endpoint after five warmups')
    args = parser.parse_args()
    if args.samples < 0:
        parser.error('--samples must be nonnegative')
    if git(args.upstream, 'rev-parse', 'HEAD') != PIN or git(args.upstream, 'diff', 'HEAD', '--', SCHEMAS):
        raise SystemExit('Expected unchanged GitLab CE 19.6.2 schemas')
    with disposable_server(args.base, prefix='ci-environment-lifecycle-') as (root, env, base, _, token):
        report = exercise(root, env, base, token, args)
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: environment lifecycle, paging, permissions and stock schemas')
