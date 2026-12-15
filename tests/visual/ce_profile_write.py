"""Compare stock and Rust profile persistence through the original CE profile form."""
import argparse
import json
import os
from pathlib import Path
import re
from urllib.parse import urlsplit
from uuid import uuid4

from playwright.sync_api import expect, sync_playwright

from ce_native_branch import ce_browser, test_instance
from fixture import api


REST_FIELDS = ('bio', 'job_title', 'location', 'pronouns', 'website_url',
               'linkedin', 'twitter', 'discord', 'github')
FORM_FIELDS = ('pronunciation', 'bluesky', 'mastodon', 'orcid')
SETTINGS = '/-/user_settings/profile'


def privacy_checkbox(page):
    return page.get_by_role('checkbox', name=re.compile("Don't display activity-related personal information"))


def snapshot(config):
    data = api(config, '/user')
    return {key: data[key] for key in REST_FIELDS} | {'company': data['organization']}


def fields_from_form(page, config):
    snapshot_values = snapshot(config)
    assert page.goto(config['base'].rstrip('/') + SETTINGS, wait_until='domcontentloaded').status == 200
    for key in FORM_FIELDS:
        snapshot_values[key] = page.locator(f'[name="user[{key}]"]').input_value()
    return snapshot_values


def submit(page, config, values):
    base = config['base'].rstrip('/')
    assert page.goto(base + SETTINGS, wait_until='domcontentloaded').status == 200
    for key, value in values.items():
        if key == 'private_profile':
            checkbox = privacy_checkbox(page)
            if checkbox.is_checked() != value:
                checkbox.press('Space')
            expect(checkbox).to_be_checked(checked=value)
        else:
            page.locator(f'[name="user[{key}]"]').filter(visible=True).fill(value or '')
    button = page.get_by_role('button', name='Update profile settings')
    button.focus()
    with page.expect_response(lambda response: urlsplit(response.url).path == SETTINGS
                              and response.request.method in ('POST', 'PUT', 'PATCH')) as submitted:
        page.keyboard.press('Enter')
    return submitted.value


def save(page, config, values, expected_rust):
    saved = submit(page, config, values)
    assert saved.ok or saved.status in (302, 303), saved.status
    assert (saved.headers.get('x-forge-lab-profile') == 'rust') == expected_rust, (
        saved.status, saved.headers.get('x-forge-lab-profile'))
    message = None
    if 'application/json' in saved.headers.get('content-type', ''):
        message = saved.json().get('message')
        assert message == 'Profile was successfully updated', message
    return saved.status, message


def reject_invalid_social(page, config, expected):
    rejected = submit(page, config, {'discord': 'invaliddiscordidabc', 'bio': 'Must remain unchanged'})
    assert 'x-forge-lab-profile' not in rejected.headers
    assert 'application/json' in rejected.headers.get('content-type', '')
    body = rejected.json()
    assert body['status'] == 'error' and 'discord user ID' in body['message'], body
    assert fields_from_form(page, config) == expected
    return rejected.status, body['message']


def save_partial(page, config, values):
    assert page.goto(config['base'].rstrip('/') + SETTINGS, wait_until='domcontentloaded').status == 200
    status, writer, message = page.evaluate('''async ({path, values}) => {
        const token = document.querySelector('meta[name="csrf-token"]').content;
        const response = await fetch(path, {method: 'PUT', headers: {
            'X-CSRF-Token': token, 'Content-Type': 'application/json', 'Accept': 'application/json'
        }, body: JSON.stringify({user: values})});
        return [response.status, response.headers.get('x-forge-lab-profile'), (await response.json()).message];
    }''', {'path': SETTINGS, 'values': values})
    assert status == 200 and writer is None and message == 'Profile was successfully updated', (status, writer)


def reject_csrf(browser, config, base, port):
    context = ce_browser.browser_context(browser, base, 'desktop', port)
    try:
        page = context.new_page()
        ce_browser.sign_in(page, config, base, True)
        assert page.goto(base + SETTINGS, wait_until='domcontentloaded').status == 200
        expect(page.locator('[name="user[bio]"]')).to_be_visible()
        prior = snapshot(config)
        with page.expect_response(lambda response: response.request.method == 'PUT'
                                  and urlsplit(response.url).path == SETTINGS) as submitted:
            page.evaluate('''async path => {
                await fetch(path, {method: 'PUT', redirect: 'manual', headers: {
                    'Content-Type': 'application/json', 'Accept': 'application/json',
                    'X-Requested-With': 'XMLHttpRequest'
                }, body: JSON.stringify({user: {bio: 'No CSRF token'}})});
            }''', SETTINGS)
        response = submitted.value
        assert response.status in (302, 303, 401, 403, 422), response.status
        assert 'x-forge-lab-profile' not in response.headers and snapshot(config) == prior
        return response.status
    finally:
        context.close()


def exercise(args, config, peer):
    base = config['base'].rstrip('/')
    assert peer['base'].rstrip('/') == base and peer['username'] != config['username']
    account = api(config, '/user')
    assert account['username'] == args.owner
    peer_baseline = snapshot(peer)
    suffix = uuid4().hex[:8]
    marker = 'Profile QA ' + suffix
    entries = {
        'bio': marker + ' — café', 'job_title': marker + ' title', 'location': marker + ' <b>city</b>',
        'pronouns': 'they/them', 'pronunciation': marker + ' spoken', 'company': marker + ' <b>team</b>',
        'website_url': 'https://example.com/' + suffix, 'linkedin': 'qa-' + suffix,
        'twitter': '@qa_' + suffix, 'discord': '123456789012345678', 'github': 'qa-' + suffix,
        'bluesky': 'did:plc:' + suffix * 3, 'mastodon': '@qa@example.invalid',
        'orcid': '0000-0001-2345-6789',
    }
    expected = entries | {'location': marker + ' city', 'company': marker + ' team'}
    peer_marker = peer_baseline | {'bio': marker + ' peer'}

    def restore(page, credential, original, changed, rust):
        actual = fields_from_form(page, credential)
        if actual != original:
            assert actual == changed, 'fixture profile changed independently'
            save(page, credential, original, rust)
        assert fields_from_form(page, credential) == original

    with sync_playwright() as driver:
        with driver.chromium.launch(executable_path=os.environ.get('CHROMIUM')) as browser:
            with ce_browser.gateway(args.gateway, base, base) as (port, _):
                stock = ce_browser.browser_context(browser, base, 'desktop', port)
                page = stock.new_page()
                try:
                    ce_browser.sign_in(page, config, base, True)
                    baseline = fields_from_form(page, config)
                    try:
                        reference = save(page, config, entries, False)
                        assert fields_from_form(page, config) == expected
                        invalid_reference = reject_invalid_social(page, config, expected)
                    finally:
                        restore(page, config, baseline, expected, False)
                finally:
                    stock.close()
                csrf_reference = reject_csrf(browser, config, base, port)

            with test_instance(args, profile_id=account['id']) as upstream, ce_browser.gateway(
                    args.gateway, upstream, base) as (port, _):
                context = ce_browser.browser_context(browser, base, 'desktop', port)
                page = context.new_page()
                try:
                    ce_browser.sign_in(page, config, base, True)
                    try:
                        assert save(page, config, entries, True) == reference
                        assert fields_from_form(page, config) == expected
                        assert reject_invalid_social(page, config, expected) == invalid_reference
                        response = page.goto(base + '/' + config['username'], wait_until='domcontentloaded')
                        assert response.status == 200
                        expect(page.locator('main')).to_contain_text(entries['bio'])
                        expect(page.locator('main')).to_contain_text(entries['job_title'])
                        expect(page.locator('main')).to_contain_text(entries['pronunciation'])
                        expect(page.locator('main a[itemprop="url"]')).to_have_attribute(
                            'href', entries['website_url'])

                        assert reject_csrf(browser, config, base, port) == csrf_reference
                        assert fields_from_form(page, config) == expected

                        # The stock controller ignores the submitted ID and uses the session identity.
                        other = ce_browser.browser_context(browser, base, 'desktop', port)
                        other_page = other.new_page()
                        try:
                            ce_browser.sign_in(other_page, peer, base, True)
                            try:
                                save_partial(other_page, peer, {'bio': peer_marker['bio'], 'id': account['id']})
                                assert snapshot(peer) == peer_marker and fields_from_form(page, config) == expected
                            finally:
                                if snapshot(peer) == peer_marker:
                                    save_partial(other_page, peer, {'bio': peer_baseline['bio']})
                                assert snapshot(peer) == peer_baseline
                        finally:
                            other.close()
                    finally:
                        restore(page, config, baseline, expected, True)
                finally:
                    context.close()

    return {'same_stock_form_response': True, 'stock_and_rust_form_status': reference[0],
            'stock_and_rust_invalid_csrf_status': csrf_reference, 'rust_write_visible_through_stock_rest': True,
            'rust_write_visible_on_original_profile': True, 'same_profile_sanitization': True,
            'invalid_social_account_rejected_without_partial_profile_write': True,
            'csrf_rejected_before_native_write': True, 'submitted_user_id_cannot_change_other_profile': True,
            'scoped_rust_writer_rejects_wrong_identity_stale_and_invalid_changes': True,
            'fixture_values_restored': True}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('gateway', 'gitaly', 'ce', 'peer-ce', 'profile-writer'):
        parser.add_argument('--' + name, required=True, type=Path)
    for name in ('container', 'relative-path', 'project', 'owner', 'peer'):
        parser.add_argument('--' + name, required=True)
    parser.add_argument('--id', required=True, type=int)
    args = parser.parse_args()
    print(json.dumps(exercise(args, json.loads(args.ce.read_text()), json.loads(args.peer_ce.read_text())), indent=2))
