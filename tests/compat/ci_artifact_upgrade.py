"""Keep a released Forge archive and encrypted dotenv report across a server upgrade."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import urlsplit
import zipfile

from ci_deployments import wait_for
from ci_rules import run_job
from run import api, smoke


def exercise(root, env, dsn, old_binary, runner):
    user = 'upgrade-ci'
    tag = 'upgrade-artifact'
    token = smoke.run(old_binary, 'create-user', user, env=env).stdout.decode().strip()

    def call(base, path, method='GET', payload=None, expected=200):
        code, result = api(base, token, path, method, payload)
        assert code == expected, (method, path, code, expected)
        return result

    def download(base, route):
        status, content = smoke.api(base, '/api/v4' + route, 'Bearer ' + token)
        assert status == 200 and content
        return content

    def database(query):
        return smoke.run('psql', dsn, '-AtX', '-v', 'ON_ERROR_STOP=1', '-c', query,
                         env=env).stdout.decode().strip()

    with smoke.application(root, env, binary=old_binary) as base:
        project = call(base, '/projects', 'POST', {
            'name': 'legacy-artifact', 'visibility': 'private', 'default_branch': 'main',
            'initialize_with_readme': True,
        }, 201)
        scope = f"/projects/{project['id']}"
        config = {
            'workflow': {'rules': [{'if': '$CI_PIPELINE_SOURCE == "api"'}]},
            'produce': {
                'tags': [tag],
                'script': ['printf old-archive > output.txt', 'printf "UPGRADE_FLAG=known\n" > values.env',
                           'echo old-artifact-produced'],
                'artifacts': {'paths': ['output.txt'], 'reports': {'dotenv': 'values.env'},
                              'expire_in': '2 hours'},
            },
        }
        call(base, scope + '/repository/commits', 'POST', {
            'branch': 'main', 'commit_message': 'Seed archive and dotenv before upgrade',
            'actions': [{'action': 'create', 'file_path': '.gitlab-ci.yml', 'content': json.dumps(config)}],
        }, 201)
        pipeline = call(base, scope + '/pipeline', 'POST', {'ref': 'main'}, 201)
        pipeline_route = scope + f"/pipelines/{pipeline['id']}"
        assert run_job(root, env, base, token, project['id'], 'main', tag, runner, {'produce'},
                       b'old-artifact-produced', 'api', settle_timeout=20)
        job, = call(base, pipeline_route + '/jobs')
        job_id = int(job['id'])
        job_route = scope + f'/jobs/{job_id}'
        archive_route = job_route + '/artifacts'
        ref_route = scope + '/jobs/artifacts/main/download?job=produce'
        before_archive = download(base, archive_route)
        assert before_archive == download(base, ref_route)
        with zipfile.ZipFile(io.BytesIO(before_archive)) as archive:
            assert archive.read('output.txt') == b'old-archive'
        dotenv = f'SELECT md5(encrypted_variables),encode(digest,\'hex\'),expires_at FROM ci_job_dotenv_reports WHERE job_id={job_id}'
        before_report = database(dotenv)
        assert len(before_report.split('|')) == 3
        expiry = job['artifacts_expire_at']
        assert expiry

    with smoke.application(root, env, port=urlsplit(base).port) as restarted:
        assert restarted == base
        assert call(base, pipeline_route)['id'] == pipeline['id']
        recovered, = call(base, pipeline_route + '/jobs')
        assert recovered['id'] == job_id and recovered['artifacts_expire_at'] == expiry
        assert before_archive == download(base, archive_route) == download(base, ref_route)
        assert database(dotenv) == before_report
        attempt = call(base, job_route + '/retry', 'POST', expected=201)
        assert attempt['id'] != job_id
        assert run_job(root, env, base, token, project['id'], 'main', tag, runner, {'produce'},
                       b'old-artifact-produced', 'api', settle_timeout=20)
        latest = wait_for(lambda: next((job for job in call(base, pipeline_route + '/jobs')
                                       if job['id'] == attempt['id'] and job['status'] == 'success'), None),
                          'retry of an existing job did not finish')
        assert any(item['file_type'] == 'dotenv' for item in latest['artifacts'])
        assert before_archive == download(base, archive_route) and database(dotenv) == before_report
    return {'pipeline_and_original_job_preserved': True, 'ref_lookup_preserved': True,
            'archive_sha256': hashlib.sha256(before_archive).hexdigest(),
            'dotenv_ciphertext_and_expiry_preserved': True, 'official_runner_retried_existing_job': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--baseline-forge', type=Path, required=True)
    parser.add_argument('--runner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='forge-artifact-upgrade-') as name:
        root, env = Path(name), os.environ.copy()
        with smoke.cluster(root, env) as dsn:
            result = exercise(root, env | {'DATABASE_URL': dsn}, dsn,
                              args.baseline_forge.resolve(), args.runner.resolve())
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
