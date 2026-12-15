"""Compare multi-project cycles and exercise Forge's shared hierarchy limit."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
from pathlib import Path
import shutil
import time
from urllib.parse import urlencode
from uuid import uuid4

from run import PIN, api, disposable_server, smoke


def wait(check):
    deadline = time.monotonic() + 40
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(0.25)
    raise AssertionError('Pipeline hierarchy did not settle')


def exercise(root, env, base, user, token, cleanup, *, check_limit):
    nonce = uuid4().hex[:8]

    def call(method, path, body=None, expected=200):
        status, data = api(base, token, path, method, body)
        assert status == expected, (method, path, status, expected)
        return data

    def create_project(name):
        project = call('POST', '/projects', {'name': f'{name}-{nonce}', 'visibility': 'private',
                       'initialize_with_readme': True}, 201)
        cleanup.callback(call, 'DELETE', f"/projects/{project['id']}", expected=202)
        return project

    def push(project, branch, config, folder, extra=None):
        checkout = root / folder
        smoke.git(env, 'init', '-b', branch, checkout)
        for path, content in {'.gitlab-ci.yml': config, **(extra or {})}.items():
            (checkout / path).write_text(content)
        smoke.git(env, 'add', '.', cwd=checkout)
        smoke.git(env, '-c', 'user.name=CI fixture', '-c', 'user.email=ci@example.invalid',
                  'commit', '-m', 'Pipeline hierarchy fixture', cwd=checkout)
        smoke.git(env, 'push', base + '/' + project['path_with_namespace'] + '.git',
                  'HEAD:refs/heads/' + branch, cwd=checkout, credentials=smoke.auth(user, token))

    def find_push(project, branch):
        query = urlencode({'ref': branch, 'source': 'push'})
        value, = wait(lambda: call('GET', f"/projects/{project['id']}/pipelines?{query}"))
        return dict(value, project_id=project['id'])

    def path(pipeline):
        return f"/projects/{pipeline['project_id']}/pipelines/{pipeline['id']}"

    left = create_project('chain-a')
    right = create_project('chain-b')

    def bridge(target, branch, *, downstream_only=True):
        workflow = 'workflow: {rules: [{if: \'$CI_PIPELINE_SOURCE == "pipeline"\'}]}\n' if downstream_only else ''
        return f"{workflow}bridge:\n  trigger:\n    project: {target['path_with_namespace']}\n    branch: {branch}\n"

    def trace(branch):
        pipeline = find_push(left, branch)
        chain = []
        for _ in range(10):
            endpoint = path(pipeline)
            record = call('GET', endpoint)
            node = ['a' if pipeline['project_id'] == left['id'] else 'b', record['ref'], record['source']]
            if record['ref'] == 'terminal':
                assert not call('GET', endpoint + '/trigger_jobs')
                wait(lambda: any(job['status'] == 'manual' for job in call('GET', endpoint + '/jobs')))
                return chain + [node]

            def settled():
                jobs = call('GET', endpoint + '/trigger_jobs')
                return jobs[0] if len(jobs) == 1 and jobs[0]['status'] in {'success', 'failed'} else None

            job = wait(settled)
            chain.append(node + [job['status'], job.get('failure_reason')])
            pipeline = job.get('downstream_pipeline')
            if pipeline is None:
                return chain
        raise AssertionError('Unbounded cross-project cycle')

    push(left, 'terminal', 'leaf: {when: manual, allow_failure: false, script: echo verified}\n', 'finite-a2')
    push(right, 'hop', bridge(left, 'terminal'), 'finite-b')
    push(left, 'enter', bridge(right, 'hop', downstream_only=False), 'finite-a')
    finite = trace('enter')
    assert finite == [['a', 'enter', 'push', 'success', None], ['b', 'hop', 'pipeline', 'success', None],
                      ['a', 'terminal', 'pipeline']], finite

    push(right, 'recursive', bridge(left, 'recursive'), 'cycle-b')
    push(left, 'recursive', bridge(right, 'recursive', downstream_only=False), 'cycle-a')
    cycle = trace('recursive')
    expected = [['a', 'recursive', 'push', 'success', None]] + [
        [project, 'recursive', 'pipeline', 'success', None] for project in ('b', 'a', 'b', 'a')]
    expected.append(['b', 'recursive', 'pipeline', 'failed', 'pipeline_loop_detected'])
    assert cycle == expected, cycle
    report = {'finite': finite, 'cycle': cycle}
    if not check_limit:
        return report

    project = create_project('hierarchy-limit')
    push(project, 'ceiling', 'left: {trigger: {include: child.yml}}\nright: {trigger: {include: child.yml}}\n',
         'ceiling', {'child.yml': 'later: {when: manual, allow_failure: false, trigger: {include: leaf.yml}}\n',
                     'leaf.yml': 'leaf: {when: manual, allow_failure: false, script: echo verified}\n'})
    pipeline = find_push(project, 'ceiling')

    def siblings():
        jobs = call('GET', path(pipeline) + '/trigger_jobs')
        children = [job['downstream_pipeline'] for job in jobs if job.get('downstream_pipeline')]
        return children if len(children) == 2 else None

    branches = wait(siblings)
    root_id = int(pipeline['id'])
    # Seed only the existing history. Competing grandchildren still use the real API and worker.
    sql = f"""WITH baseline AS (SELECT * FROM ci_pipelines WHERE id={root_id}), inserted AS (
        INSERT INTO ci_pipelines(iid,project_id,checkout_id,source,sha,branch,actor,status,child_depth)
        SELECT last_iid + n,p.project_id,gen_random_uuid(),'parent_pipeline',p.sha,p.branch,p.actor,'success',1
        FROM baseline p JOIN ci_pipeline_counters USING(project_id) CROSS JOIN generate_series(1,996) n
        RETURNING id,iid,project_id
    ), reserve AS (
        UPDATE ci_pipeline_counters SET last_iid=(SELECT max(iid) FROM inserted)
        WHERE project_id=(SELECT project_id FROM baseline)
    ) INSERT INTO ci_jobs(pipeline_id,name,stage,stage_index,script,after_script,tags,status,bridge_includes,
                          downstream_pipeline_id,retried)
      SELECT {root_id},'historical-' || id,'test',0,'{{}}','{{}}','{{}}','success',
             (SELECT bridge_includes FROM ci_jobs WHERE pipeline_id={root_id} AND name='left'),id,true
      FROM inserted"""
    smoke.run('psql', '-X', '-v', 'ON_ERROR_STOP=1', env['DATABASE_URL'], '-c', sql, env=env)
    candidates = [call('GET', path(child) + '/trigger_jobs')[0] for child in branches]
    assert all(job['status'] == 'manual' for job in candidates)
    worker_root = root / 'second-worker'
    # The server leases its repository directory. Use an exact fixture copy with the same database.
    shutil.copytree(root / 'repos', worker_root / 'repos')
    scope = f"/projects/{project['id']}/jobs"
    with smoke.application(worker_root, env), ThreadPoolExecutor(max_workers=2) as clients:
        played = list(clients.map(lambda job: call('POST', f"{scope}/{job['id']}/play"), candidates))
        assert [job['id'] for job in played] == [job['id'] for job in candidates]

        def finish():
            statuses = [call('GET', path(child) + '/trigger_jobs')[0] for child in branches]
            return statuses if all(job['status'] in {'success', 'failed'} for job in statuses) else None

        settled = wait(finish)
    assert sorted(job['status'] for job in settled) == ['failed', 'success'], [job['status'] for job in settled]
    assert [job['failure_reason'] for job in settled if job['status'] == 'failed'] == ['reached_max_pipeline_hierarchy_size']
    assert sum(job.get('downstream_pipeline') is not None for job in settled) == 1
    report['limit'] = {'previous_pipelines': 999, 'attempts': 2, 'added_pipelines': 1}
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='URL of the disposable pinned GitLab CE instance')
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    with disposable_server(args.base, prefix='f30ch-') as (root, env, base, user, token):
        if args.base:
            code, version = api(base, token, '/version')
            assert code == 200 and version['version'] == '19.6.2' and PIN.startswith(version['revision'])
        with ExitStack() as cleanup:
            report = exercise(root, env, base, user, token, cleanup, check_limit=not args.base)
    content = json.dumps(report, indent=2) + '\n'
    if args.output:
        args.output.write_text(content)
    print(content, end='')


if __name__ == '__main__':
    main()
