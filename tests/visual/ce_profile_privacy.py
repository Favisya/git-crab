"""Compare private-profile writes from the original CE form with a separate viewer."""
import argparse
import json
import os
from pathlib import Path
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_native_branch import ce_browser, test_instance
from ce_profile_write import SETTINGS, privacy_checkbox, save
from fixture import api


def exercise(args, owner, peer):
    base = owner['base'].rstrip('/')
    assert peer['base'].rstrip('/') == base and peer['username'] != owner['username']
    assert owner['username'] == args.owner and peer['username'] == args.peer
    account = api(owner, '/user')
    marker = 'Privacy QA ' + uuid4().hex[:8]

    def read():
        account = api(owner, '/user')
        return {'bio': account['bio'], 'private_profile': account['private_profile']}

    def run(browser, port, native):
        def calendar_status(page):
            return page.evaluate('''async path => (await fetch(path, {headers: {
                Accept: 'application/json'
            }})).status''', f"/users/{owner['username']}/calendar.json")

        context = ce_browser.browser_context(browser, base, 'desktop', port)
        viewer = ce_browser.browser_context(browser, base, 'desktop', port)
        try:
            page = context.new_page()
            ce_browser.sign_in(page, owner, base, True)
            initial = read()
            edited = {'bio': marker, 'private_profile': not initial['private_profile']}
            try:
                result = save(page, owner, edited, native)
                assert read() == edited
                assert page.goto(base + SETTINGS, wait_until='domcontentloaded').ok
                expect(privacy_checkbox(page)).to_be_checked(checked=edited['private_profile'])
                assert calendar_status(page) == 200
                other = viewer.new_page()
                ce_browser.sign_in(other, peer, base, True)
                assert calendar_status(other) == (404 if edited['private_profile'] else 200)
                return result
            finally:
                if read() == edited:
                    save(page, owner, initial, native)
                assert read() == initial
        finally:
            viewer.close()
            context.close()

    with sync_playwright() as driver:
        with driver.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
            with ce_browser.gateway(args.gateway, base, base) as (port, _):
                stock = run(browser, port, False)
            with test_instance(args, profile_id=account['id'], stock_gitaly=True) as upstream:
                with ce_browser.gateway(args.gateway, upstream, base) as (port, _):
                    assert run(browser, port, True) == stock

    return {'rust_updates_privacy_and_bio_from_original_profile_form': True,
            'same_form_status': stock[0],
            'profile_checkbox_and_independent_rest_see_saved_privacy': True,
            'owner_and_fresh_viewer_match_calendar_permissions': True,
            'stale_mixed_write_changes_neither_field': True,
            'fixture_privacy_and_bio_restored': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'profile-writer'):
        parser.add_argument('--' + name, required=True, type=Path)
    for name in ('container', 'relative-path', 'project', 'owner', 'peer'):
        parser.add_argument('--' + name, required=True)
    parser.add_argument('--id', required=True, type=int)
    args = parser.parse_args()
    print(json.dumps(exercise(args, json.loads(args.ce.read_text()), json.loads(args.peer_ce.read_text())), indent=2))
