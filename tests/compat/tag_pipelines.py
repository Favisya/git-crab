"""Run ordinary Git and REST tag creation with the same pipeline fixture on either server."""
import argparse
import json
from pathlib import Path
import time
import uuid
from urllib.parse import urlencode

from run import api, disposable_server, smoke


def exercise(root, env, base, owner, token):
    name = 'tag-pipelines-' + uuid.uuid4().hex[:8]
    status, project = api(base, token, '/projects', 'POST', {
        'name': name, 'visibility': 'private', 'default_branch': 'main', 'auto_devops_enabled': False,
    })
    assert status == 201, status
    scope = f"/projects/{project['id']}"
    remote = f"{base}/{project['path_with_namespace']}.git"
    credentials = smoke.auth(owner, token)
    work = root / 'tag-pipeline-repo'
    smoke.git(env, 'init', '-b', 'main', work)
    (work / '.gitlab-ci.yml').write_text(f'hello:\n  tags: [{name}]\n  script: echo hello\n')
    smoke.git(env, 'add', '.', cwd=work)
    smoke.git(env, '-c', 'user.name=Tag pipeline QA', '-c', 'user.email=qa@example.test',
              'commit', '-m', 'Add CI fixture', cwd=work)
    head = smoke.git(env, 'rev-parse', 'HEAD', cwd=work).stdout.decode().strip()
    smoke.git(env, 'push', remote, 'HEAD:refs/heads/main', cwd=work, credentials=credentials)

    def call(path, query=None):
        address = scope + path + ('?' + urlencode(query) if query else '')
        code, data = api(base, token, address)
        assert code == 200, (path, code)
        return data

    def pipeline(name, is_tag):
        end = time.monotonic() + 30
        while time.monotonic() < end:
            rows = call('/pipelines', {'ref': name, 'source': 'push'})
            if rows:
                found, = rows
                assert found['sha'] == head and found['ref'] == name
                detail = call(f"/pipelines/{found['id']}")
                assert detail['source'] == 'push' and detail['tag'] is is_tag
                jobs = call(f"/pipelines/{found['id']}/jobs")
                assert len(jobs) == 1 and jobs[0]['name'] == 'hello'
                return found['id']
            time.sleep(.3)
        raise AssertionError(f'missing push pipeline for {name}')

    branch_id = pipeline('main', False)
    light, annotated = 'release/lightweight', 'release/annotated'
    smoke.git(env, 'tag', light, cwd=work)
    smoke.git(env, '-c', 'user.name=Tag pipeline QA', '-c', 'user.email=qa@example.test',
              'tag', '-m', 'Annotated release', annotated, cwd=work)
    tag_object = smoke.git(env, 'rev-parse', f'refs/tags/{annotated}', cwd=work).stdout.decode().strip()
    assert tag_object != head
    smoke.git(env, 'push', remote, *[f'refs/tags/{name}' for name in (light, annotated)],
              cwd=work, credentials=credentials)
    ids = [pipeline(light, True), pipeline(annotated, True)]

    from_api = 'release/from-api'
    status, created = api(base, token, scope + '/repository/tags', 'POST', {
        'tag_name': from_api, 'ref': head, 'message': 'Created using REST',
    })
    assert status == 201 and created['commit']['id'] == head, status
    ids.append(pipeline(from_api, True))
    assert len(set(ids + [branch_id])) == 4
    smoke.git(env, 'push', remote, f':refs/tags/{light}', cwd=work, credentials=credentials)
    after = call('/pipelines', {'source': 'push'})
    assert sorted(item['id'] for item in after) == sorted(ids + [branch_id])
    end = time.monotonic() + 15
    while True:
        payloads = [event['push_data'] for event in call('/events') if event.get('push_data')]
        if any(item['action'] == 'removed' and item['ref'] == light for item in payloads):
            break
        assert time.monotonic() < end
        time.sleep(.2)
    created_events = {item['ref']: item for item in payloads if item['action'] == 'created'}
    for name in (light, annotated, from_api):
        assert created_events[name]['ref_type'] == 'tag' and created_events[name]['commit_count'] == 1
        assert created_events[name]['commit_title'] == 'Add CI fixture'
    assert created_events[light]['commit_to'] == head
    assert created_events[annotated]['commit_to'] == tag_object
    return {'project': project['path_with_namespace'], 'head': head, 'annotated_tag_object': tag_object,
            'git_lightweight_tag': ids[0], 'git_annotated_tag': ids[1], 'rest_annotated_tag': ids[2],
            'deleting_tag_keeps_pipeline_history': True, 'tag_activity_keeps_raw_object_id': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Use a disposable instance with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    with disposable_server(args.base, prefix='tag-pipelines-') as (root, env, base, owner, token):
        report = exercise(root, env, base, owner, token)
    if args.output:
        args.output.write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: branch pipeline and lightweight, annotated and REST tag pipelines on the correct commit')
