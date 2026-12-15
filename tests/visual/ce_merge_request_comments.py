"""Compare ordinary merge request discussion writes from the original CE interface."""
import argparse
import base64
from contextlib import ExitStack, contextmanager
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import tempfile
from urllib.parse import urlsplit
from urllib.request import Request, urlopen
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_native_branch import ce_browser, test_instance
from ce_work_item_updates import PIN, SCHEMA_DIR
from fixture import api, git, prepare

ATTESTATION = 'x-forge-lab-merge-request-comment'
NOTE_SCHEMA = 'public_api/v4/notes.json'


def write_response(value):
    return value.request.method == 'POST' and urlsplit(value.url).path.endswith(('/notes', '/notes.json'))


def fill_editor(scope, test_id, markdown):
    editor = scope.get_by_test_id(test_id).and_(scope.locator('textarea:visible'))
    switch = scope.get_by_role('button', name='Switch to plain text editing')
    expect(editor.or_(switch)).to_be_visible(timeout=30000)
    if not editor.is_visible():
        switch.click()
    editor.fill(markdown)


@contextmanager
def merge_request_fixture(args, owner, peer, *, namespace_id=None):
    base = owner['base'].rstrip('/')
    assert peer['base'].rstrip('/') == base and peer['username'] != owner['username']
    args.owner, args.peer = owner['username'], peer['username']
    label = 'mr-comment-qa-' + uuid4().hex[:8]
    attributes = {'name': label, 'visibility': 'private', 'default_branch': 'main'}
    if namespace_id is not None:
        attributes['namespace_id'] = namespace_id
    project = api(owner, '/projects', 'POST', attributes)
    project_api = f"/projects/{project['id']}"

    def remove(path, status=204):
        request = Request(base + '/api/v4' + path, method='DELETE',
                          headers={'PRIVATE-TOKEN': owner['token']})
        with urlopen(request, timeout=30) as response:
            assert response.status == status

    with ExitStack() as cleanup:
        cleanup.callback(remove, project_api, 202)
        root = Path(cleanup.enter_context(tempfile.TemporaryDirectory(prefix='ce-mr-notes-')))
        prepare(root)
        args.project, args.id = project['path_with_namespace'], project['id']
        digest = sha256(str(args.id).encode()).hexdigest()
        args.relative_path = f'@hashed/{digest[:2]}/{digest[2:4]}/{digest}.git'
        identity = base64.b64encode(f"{owner['username']}:{owner['token']}".encode()).decode()
        git(root, 'push', f'{base}/{args.project}.git', 'main:refs/heads/main',
            'docs-update:refs/heads/docs-update', env={
                'GIT_TERMINAL_PROMPT': '0', 'GIT_CONFIG_COUNT': '1',
                'GIT_CONFIG_KEY_0': 'http.extraHeader',
                'GIT_CONFIG_VALUE_0': 'Authorization: Basic ' + identity,
            })
        mr = api(owner, project_api + '/merge_requests', 'POST',
                 {'title': 'Review the configuration example', 'source_branch': 'docs-update', 'target_branch': 'main'})
        yield base, project_api, mr, remove


def exercise(args, owner, peer):
    with merge_request_fixture(args, owner, peer) as (base, project_api, mr, remove):
        mr_api = project_api + f"/merge_requests/{mr['iid']}"
        notes = mr_api + '/notes'
        url = base + '/' + args.project + f"/-/merge_requests/{mr['iid']}"

        def run(browser, port, native):
            unique = uuid4().hex[:8]
            with ExitStack() as notes_cleanup:
                context = ce_browser.browser_context(browser, base, 'desktop', port)
                notes_cleanup.callback(context.close)
                page = context.new_page()
                ce_browser.sign_in(page, owner, base, True)
                assert page.goto(url, wait_until='domcontentloaded').status == 200

                def submit(button, markdown):
                    with page.expect_response(write_response, timeout=30000) as submitted:
                        button.click()
                    response = submitted.value
                    assert response.status == 200, response.status
                    rows = [row for row in api(owner, notes) if row['body'] == markdown]
                    assert len(rows) == 1, len(rows)
                    note, = rows
                    notes_cleanup.callback(remove, notes + f"/{note['id']}")
                    assert (response.headers.get(ATTESTATION) == 'rust') == native, response.headers.get(ATTESTATION)
                    return note, response

                form = page.get_by_test_id('comment-form')
                comment_body = f"Author's **ordinary {unique}** — Markdown"
                fill_editor(form, 'comment-field', comment_body)
                comment, _ = submit(form.get_by_role('button', name='Comment', exact=True), comment_body)
                expect(page.locator(f"#note_{comment['id']} strong")).to_have_text(f'ordinary {unique}')

                thread_body = f"Author's **thread {unique}** — Markdown"
                fill_editor(form, 'comment-field', thread_body)
                form.get_by_test_id('comment-button').locator('button[aria-expanded]').click()
                form.get_by_role('option', name='Start thread', exact=False).click()
                first, post = submit(form.get_by_role('button', name='Start thread', exact=True), thread_body)
                thread = page.get_by_test_id('discussion-content').filter(has=page.locator(f"#note_{first['id']}"))

                reply_body = f"Author's **reply {unique}** — Markdown"
                thread.get_by_test_id('discussion-reply-tab').click()
                fill_editor(thread, 'reply-field', reply_body)
                reply_button = thread.get_by_test_id('reply-comment-button').or_(thread.get_by_test_id('comment-now-button'))
                reply, _ = submit(reply_button, reply_body)
                rendered_reply = page.locator(f"#note_{reply['id']} strong")
                expect(rendered_reply).to_have_text(f'reply {unique}')
                assert page.reload(wait_until='domcontentloaded').status == 200
                expect(page.locator(f"#note_{first['id']} strong")).to_have_text(f'thread {unique}')
                expand = thread.get_by_role('button', name='Expand replies', exact=True)
                expect(rendered_reply.or_(expand)).to_be_visible(timeout=30000)
                if not rendered_reply.is_visible():
                    expand.click()
                expect(rendered_reply).to_have_text(f'reply {unique}')

                discussions = api(owner, mr_api + '/discussions')
                thread_api, = [entry for entry in discussions
                               if entry['notes'][0]['id'] == first['id']]
                assert not thread_api['individual_note']
                assert [note['id'] for note in thread_api['notes']] == [first['id'], reply['id']]
                assert [note['body'] for note in thread_api['notes']] == [thread_body, reply_body]
                assert all(note['author']['username'] == owner['username'] and not note['internal']
                           and not note['system'] for note in (comment, first, reply))
                verifier = Path(__file__).resolve().parents[1] / 'compat' / 'schemas.rb'
                checked = subprocess.run(
                    [os.environ.get('RUBY', 'ruby'), verifier, args.upstream / SCHEMA_DIR],
                    input=json.dumps([{'route': notes, 'schema': NOTE_SCHEMA, 'http': 200,
                                       'body': [comment, first, reply]}]),
                    capture_output=True, text=True, check=True,
                )
                assert not json.loads(checked.stdout)[0]['errors'], checked.stdout

                target = post.url
                data = post.request.post_data_json
                data['note']['note'] = ''

                def send_from(session):
                    with session.expect_response(write_response) as submitted:
                        session.evaluate('''async ({ target, data }) => {
                            await fetch(target, {
                                method: 'POST',
                                headers: {
                                    'X-CSRF-Token': document.querySelector('meta[name="csrf-token"]').content,
                                    'Content-Type': 'application/json',
                                    'Accept': 'application/json',
                                },
                                body: JSON.stringify(data),
                            });
                        }''', {'target': target, 'data': data})
                    return submitted.value

                invalid = send_from(page)
                assert invalid.status == 422 and ATTESTATION not in invalid.headers
                invalid_payload = invalid.json()

                outsider = ce_browser.browser_context(browser, base, 'desktop', port)
                notes_cleanup.callback(outsider.close)
                denied = outsider.new_page()
                ce_browser.sign_in(denied, peer, base, True)
                assert denied.goto(url, wait_until='domcontentloaded').status == 404
                assert denied.goto(base + '/-/user_settings/profile', wait_until='domcontentloaded').ok
                data['note']['note'] = 'A user outside the private project must not comment'
                refusal = send_from(denied)
                assert refusal.status in (403, 404) and ATTESTATION not in refusal.headers
                assert not any(row['body'] == data['note']['note'] for row in api(owner, notes))
                return invalid_payload, refusal.status

        with sync_playwright() as playwright:
            with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                with ce_browser.gateway(args.gateway, base, base) as (port, _):
                    stock = run(browser, port, False)
                with test_instance(args, merge_request_id=mr['id']) as upstream, ce_browser.gateway(
                        args.gateway, upstream, base) as (port, _):
                    assert run(browser, port, True) == stock
    return {
        'original_comment_thread_reply_forms_write_through_rust': True,
        'markdown_rendering_and_thread_identity_match_after_reload': True,
        'independent_rest_reads_match_and_pass_stock_schema': True,
        'invalid_comment_and_nonmember_refusals_match': True,
        'outer_rails_transaction_rolls_back_rust_insert': True,
        'fixture_marked_for_deletion': True,
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'work-item-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    options = parser.parse_args()
    assert git(options.upstream, 'rev-parse', 'HEAD') == PIN
    git(options.upstream, 'diff', '--quiet', 'HEAD', '--', SCHEMA_DIR)
    print(json.dumps(exercise(options, json.loads(options.ce.read_text()),
                              json.loads(options.peer_ce.read_text())), indent=2))
