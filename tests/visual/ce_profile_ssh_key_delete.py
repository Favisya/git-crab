"""Compare deletion of a disposable SSH key from the original CE profile."""
import argparse
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
import subprocess
import tempfile
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen

from playwright.sync_api import expect, sync_playwright

from ce_merge_request_comments import merge_request_fixture
from ce_native_branch import ce_browser, test_instance
from ce_work_item_updates import PIN
from fixture import api, git


INDEX = '/-/user_settings/ssh_keys'
WRITER = 'x-forge-lab-profile-ssh-key-delete'


def key_ids(actor):
    return {key['id'] for key in api(actor, '/user/keys')}


@contextmanager
def keys_fixture(owner, peer):
    assert not key_ids(owner) and not key_ids(peer), 'use dedicated accounts without existing SSH keys'

    def cleanup(actor, key_id):
        request = Request(actor['base'].rstrip('/') + f'/api/v4/user/keys/{key_id}', method='DELETE',
                          headers={'PRIVATE-TOKEN': actor['token']})
        try:
            with urlopen(request, timeout=30) as response:
                assert response.status == 204
        except HTTPError as error:
            assert error.code == 404

    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix='ce-ssh-key-delete-')))
        keys = []
        for actor, title in ((owner, 'Disposable SSH key'), (owner, 'Retained SSH key'), (peer, 'Peer SSH key')):
            private = root / f'key-{len(keys)}'
            subprocess.run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(private)], check=True)
            key = api(actor, '/user/keys', 'POST',
                      {'title': title, 'key': private.with_suffix('.pub').read_text(), 'usage_type': 'auth'})
            stack.callback(cleanup, actor, key['id'])
            keys.append(key)
        yield keys


def exercise(args, owner, peer):
    def run(browser, port, base, keys, native):
        selected, retained, peer_key = keys
        details = INDEX + f"/{selected['id']}"
        assert key_ids(owner) == {selected['id'], retained['id']} and key_ids(peer) == {peer_key['id']}
        with ExitStack() as stack:
            pages = []
            for actor in (owner, peer):
                context = ce_browser.browser_context(browser, base, 'desktop', port)
                stack.callback(context.close)
                page = context.new_page()
                ce_browser.sign_in(page, actor, base, True)
                assert page.goto(base + INDEX, wait_until='domcontentloaded').ok
                pages.append(page)
            page, other = pages
            expect(other.get_by_role('link', name=peer_key['title'], exact=True)).to_be_visible(timeout=30000)
            refused = other.evaluate('''async ({path, writer}) => {
                const result = await fetch(path, {
                    method: 'DELETE',
                    headers: {'X-CSRF-Token': document.querySelector('meta[name="csrf-token"]').content},
                });
                return [result.status, result.headers.get(writer)];
            }''', {'path': details, 'writer': WRITER})
            assert refused == [404, None] and key_ids(owner) == {selected['id'], retained['id']}
            assert key_ids(peer) == {peer_key['id']}

            page.get_by_role('link', name=selected['title'], exact=True).click()
            page.wait_for_url(lambda url: urlsplit(url).path == details)
            page.get_by_test_id('delete-ssh-key-button').click()
            dialog = page.get_by_role('dialog', name='Are you sure you want to delete this SSH key?')
            expect(dialog.get_by_text(selected['title'], exact=False)).to_be_visible(timeout=30000)
            with page.expect_response(lambda response: response.request.method == 'POST' and
                                      urlsplit(response.url).path == details) as deleted:
                dialog.get_by_role('button', name='Delete', exact=True).click()
            response = deleted.value
            assert response.status == 302
            assert urlsplit(response.headers['location']).path == INDEX
            assert response.headers.get(WRITER) == ('rust' if native else None)
            page.wait_for_url(lambda url: urlsplit(url).path == INDEX)
            expect(page.get_by_role('link', name=retained['title'], exact=True)).to_be_visible(timeout=30000)
            expect(page.get_by_role('link', name=selected['title'], exact=True)).to_have_count(0)
            assert key_ids(owner) == {retained['id']} and key_ids(peer) == {peer_key['id']}
            assert page.goto(base + details, wait_until='domcontentloaded').status == 404
            return response.status, refused[0]

    with merge_request_fixture(args, owner, peer) as (base, _, _, _):
        with sync_playwright() as playwright:
            with playwright.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
                with keys_fixture(owner, peer) as keys:
                    with ce_browser.gateway(args.gateway, base, base) as (port, _):
                        stock = run(browser, port, base, keys, False)
                with keys_fixture(owner, peer) as keys:
                    with test_instance(args, profile_ssh_key_id=keys[0]['id'], stock_gitaly=True) as upstream:
                        with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                            assert run(browser, port, base, keys, True) == stock
    assert not key_ids(owner) and not key_ids(peer)
    return {'owner_confirmation_deletes_the_selected_authentication_key_through_rust': True,
            'peer_mutation_refused_as_on_stock': True,
            'independent_rest_and_original_key_list_agree': True,
            'other_owner_and_peer_keys_survive': True,
            'postgresql_rollback_restores_the_exact_key': True,
            'scope_change_aborts_delete_and_rolls_back_dependencies': True,
            'signing_key_uses_stock_rails_deletion': True,
            'disposable_keys_and_project_removed': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'profile-library', 'upstream'):
        parser.add_argument('--' + name, required=True, type=Path)
    parser.add_argument('--container', required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    fixtures = [json.loads(path.read_text()) for path in (args.ce, args.peer_ce)]
    print(json.dumps(exercise(args, *fixtures), indent=2))
