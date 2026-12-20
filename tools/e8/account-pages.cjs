'use strict';

const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { dirname, join } = require('node:path');

async function accountPages(base, label, project, developer) {
    // Round B removes its load keys before this pass. Look up the surviving
    // source key by title and public material since the target assigns its ID.
    const source = process.env.E7_SIDE === 'ce' ? 'forge' : 'ce';
    const root = process.env.E8_REPLAY === '1'
        ? join(dirname(process.env.E8_A), '..', source, 'git')
        : join(dirname(process.env.E7_CREDS), 'git');
    const title = label + '-git-developer';
    // The trailing OpenSSH comment is optional and may be discarded.
    const fields = value => value.trim().split(/\s+/).slice(0, 2);
    const pub = fields(readFileSync(join(root, 'developer.pub'), 'utf8'));
    const keys = await fetch(base + '/api/v4/user/keys', {
        headers: { 'PRIVATE-TOKEN': developer.token }, redirect: 'error', signal: AbortSignal.timeout(30000),
    });
    assert.equal(keys.status, 200);
    const matching = (await keys.json()).filter(row => row.title === title);
    assert.equal(matching.length, 1);
    assert.deepEqual(fields(matching[0].key), pub);
    const key = matching[0].id;
    assert.ok(Number.isSafeInteger(key) && key > 0);
    const text = (main, value) => main.getByText(value, { exact: true })
        .filter({ visible: true }).first().waitFor();
    const explore = (family, empty) => async main => {
        const path = '/explore/' + family;
        const page = main.page();
        await text(main, 'Explore ' + family);
        await text(main, empty);
        assert.equal(await main.locator('a[href$="/' + family + '/new"]:visible').count(), 0);
        assert.ok(!(await page.content()).includes(label));
        await main.locator('a[href$="' + path + '/inactive"]').filter({ hasText: 'Inactive' }).click();
        await page.waitForURL(base + path + '/inactive');
        await text(main, 'No inactive ' + family + ' found');
    };
    return { key, checks: {
        'recovery/request': async main => {
            const form = main.locator('form[method="post"][action="/users/password"]');
            const email = form.locator('input[name="user[email]"][type="email"][required]');
            await email.waitFor();
            assert.equal(await email.inputValue(), '');
            assert.ok(await email.isEditable());
            await email.fill('invalid');
            assert.ok(await email.evaluate(el => el.validity.typeMismatch));
            await form.getByRole('button', { name: 'Reset password', exact: true }).waitFor();
            await main.locator('a[href^="/users/sign_in"]').filter({ hasText: 'Sign in' }).waitFor();
        },
        'home/dashboard': async main => {
            const user = await main.page().request.get('/api/v4/user', { maxRedirects: 0 });
            assert.equal(user.status(), 200);
            const greeting = main.getByTestId('greeting-name');
            await greeting.waitFor();
            assert.equal((await greeting.innerText()).trim(), (await user.json()).name);
            const todos = main.getByTestId('homepage-todos-widget');
            await todos.getByText('All your to-do items are done.', { exact: false }).waitFor();
            await todos.locator('a[href$="/dashboard/todos"]').filter({ hasText: 'All to-do items' }).waitFor();
            const reviews = main.getByTestId('homepage-merge-requests-widget');
            await text(reviews, 'No merge requests assigned to you.');
            await reviews.getByRole('tab', { name: /Review requested/ }).click();
            await text(reviews, 'No merge requests to review.');
        },
        'personal/help': async main => {
            await text(main, 'Quick help');
            await main.locator('a[href$="/help/instance_configuration"]')
                .filter({ hasText: 'Check the current instance configuration.' }).waitFor();
            await main.getByRole('button', { name: 'Use shortcuts', exact: true }).waitFor();
        },
        'explore/projects': explore('projects', 'Explore and collaborate on open-source projects'),
        'explore/groups': explore('groups', 'Explore active groups'),
        'account/email': async main => {
            const user = await main.page().request.get('/api/v4/user', { maxRedirects: 0 });
            assert.equal(user.status(), 200);
            const { email } = await user.json();
            assert.match(email, /@/);
            await text(main, email);
            await main.getByText(/Primary email/).first().waitFor();
            await main.getByTestId('toggle-email-address-field').click();
            await main.locator('input[name="email[email]"]').waitFor();
        },
        'account/notifications': async main => {
            await text(main, 'Global notification level');
            await main.locator('button').filter({ hasText: 'Use primary email' }).first().waitFor();
            await main.locator('[name="user[notified_of_own_activity]"][type="checkbox"]').waitFor();
        },
        'account/SSH list': async main => {
            await main.getByRole('button', { name: 'Add new key' }).waitFor();
            await main.locator('a[href$="/-/user_settings/ssh_keys/' + key + '"]').filter({ hasText: title }).waitFor();
        },
        'account/SSH detail': async main => {
            await text(main, 'SSH Key: ' + title);
            await main.getByText(pub.join(' '), { exact: false }).first().waitFor();
        },
        // The token index and 2FA enrollment pages provision credentials
        // even on GET. The two creation forms below are read-only.
        'account/legacy token': async main => {
            await text(main, 'Generate legacy token');
            await main.getByTestId('access-token-name-field').waitFor();
            await main.locator('input[type="checkbox"][value="read_repository"]').waitFor();
            await main.getByRole('button', { name: 'Generate token', exact: true }).waitFor();
        },
        'account/granular token': async main => {
            await text(main, 'Generate fine-grained token');
            await main.locator('input[name="group-access"]').first().waitFor();
            await main.getByRole('button', { name: 'Toggle Repository category' }).waitFor();
            await main.getByRole('button', { name: 'Generate token', exact: true }).waitFor();
        },
        'account/sessions': async main => {
            await text(main, 'Active sessions');
            await text(main, 'This is your current session');
            await main.getByText(/Chrome on (GNU\/)?Linux/).first().waitFor();
        },
        'personal/projects': async main => {
            await main.locator('a[href$="/projects/new"]').first().waitFor();
            await main.locator('a[href$="' + project + '"]').filter({ hasText: label + '-git' }).first().waitFor();
        },
        'personal/groups': async main => {
            await main.locator('a[href$="/groups/new"]').first().waitFor();
            await main.locator('a[href$="/explore/groups"]').first().waitFor();
            await main.getByText("You don't have any groups yet.", { exact: false }).first().waitFor();
        },
        'personal/activity': async main => {
            const filter = main.getByRole('combobox', { name: 'Activity filter' });
            await filter.or(main.getByText('Your activity', { exact: true }).filter({ visible: true })).waitFor();
            if (await filter.isVisible()) {
                assert.equal(await filter.inputValue(), 'your_activity');
                assert.ok((await filter.textContent()).includes('Followed users'));
            } else {
                await text(main, 'Followed users');
            }
            // The most recent event can belong to any of the four projects.
            await main.getByText(label + '-', { exact: false }).filter({ visible: true }).first().waitFor();
        },
        'personal/todos': async main => {
            for (const state of ['pending', 'done']) {
                const items = await main.page().request.get('/api/v4/todos?state=' + state, { maxRedirects: 0 });
                assert.equal(items.status(), 200);
                assert.deepEqual(await items.json(), []);
            }
            await text(main, 'Your To-Do List shows what to work on next');
            await text(main, "It's how you always know what to work on next.");
        },
        'personal/assigned MRs': async main => {
            const counts = await main.page().request.get('/api/v4/user_counts', { maxRedirects: 0 });
            assert.equal(counts.status(), 200);
            const result = await counts.json();
            assert.equal(result.assigned_merge_requests, 0);
            assert.equal(result.review_requested_merge_requests, 0);
            await main.getByRole('heading', { name: 'Merge requests', exact: true }).waitFor();
            await text(main, 'No merge requests match this list.');
            assert.equal(await main.locator('a[href*="/-/merge_requests/"]:visible').count(), 0);
        },
        'personal/assigned issues': async main => {
            for (const state of ['Open', 'Closed', 'All']) await text(main, state);
            await text(main, 'Please select at least one filter to see results');
        },
        'groups/create': async main => {
            await text(main, 'Create new group');
            await main.locator('a[href="#create-group-pane"]').click();
            await main.getByTestId('group-name-field').filter({ visible: true }).waitFor();
            await main.getByTestId('group-path-field').filter({ visible: true }).waitFor();
        },
        'projects/create': async main => {
            await text(main, 'Create new project');
            await main.locator('a[href="#blank_project"]').click();
            await main.getByTestId('project-name').filter({ visible: true }).waitFor();
            await main.getByTestId('project-path').filter({ visible: true }).waitFor();
        },
    } };
}

module.exports = { accountPages };
