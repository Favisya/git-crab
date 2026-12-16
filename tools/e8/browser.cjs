'use strict';

const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { readFileSync } = require('node:fs');
const { dirname, join } = require('node:path');
const { createHash, X509Certificate } = require('node:crypto');
const { chromium } = require('playwright');
const { openContext } = require('../../tests/visual/web_browser.cjs');

const { E7_BASE: base, E7_LABEL: label } = process.env;
assert.match(base, /^https?:\/\/127\.0\.0\.1:\d+$/);
const credentials = JSON.parse(readFileSync(process.env.E7_CREDS));

async function launch() {
    const args = [];
    if (base.startsWith('https:')) {
        const cert = new X509Certificate(readFileSync(process.env.E7_CA));
        const key = cert.publicKey.export({ type: 'spki', format: 'der' });
        args.push('--ignore-certificate-errors-spki-list=' + createHash('sha256').update(key).digest('base64'));
    }
    return chromium.launch({ executablePath: process.env.CHROMIUM || '/usr/bin/chromium', args });
}

async function login(browser, actor) {
    const ctx = await openContext(browser, { base }, 'en-US', 'desktop');
    try {
        // Omnibus advertises HTTP behind the local TLS edge (tools/e7/edge.cjs).
        // Keep this one CE fetch on the edge. All other origins remain blocked.
        if (process.env.E7_SIDE === 'ce' && base === 'https://127.0.0.1:18446') {
            await ctx.addInitScript(() => {
                const fetch = window.fetch;
                window.fetch = function (url, options) {
                    if (String(url) === 'http://127.0.0.1:18446/api/graphql' && options?.method === 'POST')
                        url = '/api/graphql';
                    return fetch.call(this, url, options);
                };
            });
        }
        const page = await ctx.newPage();
        await page.goto('/users/sign_in');
        await page.locator('[name="user[login]"]').fill(actor.username);
        const password = page.locator('[name="user[password]"]');
        await password.fill(actor.password);
        await password.press('Enter');
        await page.waitForURL(url => url.pathname !== '/users/sign_in');
        const user = await page.request.get('/api/v4/user', { maxRedirects: 0 });
        assert.equal(user.status(), 200);
        assert.equal((await user.json()).username, actor.username);
        return page;
    } catch (error) {
        await ctx.close();
        throw error;
    }
}

async function logout(page) {
    try {
        const menu = page.getByTestId('user-menu-toggle');
        if (!(await menu.isVisible())) await page.goto('/');
        await menu.click();
        await page.getByTestId('sign-out-link').click();
        await page.waitForURL(url => url.pathname === '/users/sign_in');
        const user = await page.request.get('/api/v4/user', { maxRedirects: 0 });
        assert.equal(user.status(), 401);
        page.context().assertClean();
    } finally {
        await page.context().close();
    }
}

module.exports = { launch, login, logout, base, credentials };

async function projectCases(page, project, api) {
    const replay = process.env.E8_REPLAY === '1';
    const tag = replay ? 'v2' : 'v1';
    const iid = replay ? '2' : '1';
    const title = replay ? 'Review-b' : 'Review';
    const source = replay ? 'feature-03' : 'feature-01';
    const environment = replay ? 'staging-b' : 'staging';
    const environments = await page.request.get(api + '/environments', { maxRedirects: 0 });
    assert.equal(environments.status(), 200);
    const matches = (await environments.json()).filter(row => row.name === environment && row.state === 'available');
    assert.equal(matches.length, 1);
    const envId = matches[0].id;
    assert.ok(Number.isSafeInteger(envId) && envId > 0);
    const repo = join(dirname(process.env.E7_CREDS), 'git/repo');
    const head = execFileSync('git', ['-C', repo, 'rev-parse', 'main'], { encoding: 'utf8' }).trim();
    assert.match(head, /^[a-f0-9]{40}$/);

    // Check visible destinations, not just text in a sidebar or a serialized payload.
    const link = (main, path, text) => main.locator('a[href*="' + project + '/-/' + path + '"]')
        .filter({ hasText: text }).first();
    const commit = main => link(main, 'commit/' + head, 'Commit 63').waitFor();
    const file = main => link(main, 'blob/main/file-00.bin', 'file-00.bin').waitFor();
    const newRef = kind => async main => {
        const name = main.locator('input[name="' + kind + '_name"]');
        await name.waitFor();
        assert.ok(await name.isEditable());
        await main.getByRole('button', { name: 'main', exact: true }).waitFor();
        await main.getByRole('button', { name: 'Create ' + kind, exact: true }).waitFor();
        await link(main, kind === 'tag' ? 'tags' : 'branches', 'Cancel').waitFor();
    };
    const environmentForm = editing => async main => {
        const name = main.locator('input[name="environment[name]"]');
        await name.waitFor();
        assert.equal(await name.inputValue(), editing ? environment : '');
        assert.equal(await name.isEditable(), !editing);
        await main.getByRole('button', { name: 'Save', exact: true }).waitFor();
    };
    const checks = {
        'repository/home': async main => {
            await link(main, 'commits/main', '64 Commits').waitFor();
            await link(main, 'branches', '32 Branches').waitFor();
            await file(main);
        },
        'repository/tree': async main => {
            await file(main);
            await commit(main);
        },
        'repository/history': async main => {
            await commit(main);
            await main.getByRole('link', { name: 'Commit 62', exact: true }).first().waitFor();
        },
        'repository/branches': async main => {
            await link(main, 'tree/' + source, source).waitFor();
            const ref = replay ? 'feature-05' : 'feature-02';
            await main.locator('li').filter({ has: main.page().locator('a[href*="/-/tree/' + ref + '"]') })
                .getByText('protected', { exact: true }).first().waitFor();
        },
        'repository/new branch': newRef('branch'),
        'repository/tags': async main => {
            await link(main, 'tags/' + tag, tag).waitFor();
            await commit(main);
        },
        'repository/tag': async main => {
            await link(main, 'releases/' + tag, tag).waitFor();
            await commit(main);
        },
        'repository/new tag': newRef('tag'),
        'repository/compare': async main => {
            await main.getByRole('button', { name: 'Select branch/tag', exact: true }).nth(1).waitFor();
            const incoming = main.locator('input[name="straight"][value="false"]');
            const all = main.locator('input[name="straight"][value="true"]');
            assert.ok(await incoming.isChecked());
            await main.getByText('Include changes to target after source was created', { exact: true }).click();
            assert.ok(await all.isChecked() && !(await incoming.isChecked()));
        },
        'merge requests/list': async main => {
            await link(main, 'merge_requests/' + iid, title).waitFor();
            await main.getByText(credentials.developer.username, { exact: true }).first().waitFor();
        },
        'merge requests/detail': async main => {
            await main.getByText(title, { exact: true }).first().waitFor();
            await link(main, 'tree/' + source, source).waitFor();
            await link(main, 'tree/main', 'main').waitFor();
            await main.getByText('Please review', { exact: true }).first().waitFor();
        },
        'environments/list': async main => {
            await link(main, 'environments/' + envId, environment).waitFor();
            await main.getByText('There are no deployments for this environment yet.').first().waitFor();
        },
        'environments/create': environmentForm(false),
        'environments/edit': environmentForm(true),
    };

    // Bind each assertion to the registered URL, CE page identity, entry and role.
    const inventory = join(__dirname, '../../tests/fixtures/ce-19.6.2/ce-web-routes.tsv');
    const rows = readFileSync(inventory, 'utf8').trimEnd().split('\n').slice(1);
    const ids = { repository: tag, 'merge requests': iid, environments: envId };
    const cases = [];
    for (const row of rows) {
        const [family, state, pattern, , role, action, , entry, , , kind] = row.split('\t');
        const name = family + '/' + state;
        if (!Object.hasOwn(checks, name)) continue;
        assert.equal(kind, 'upstream');
        assert.ok(['reporter', 'developer'].includes(role));
        const path = pattern.replace('/P', project).replace('*id', 'main').replace(':id', ids[family]);
        const chunk = '/pages.' + (entry === '=' ? action : entry).replaceAll('/', '.') + '.';
        cases.push({ name, path, role, chunk, id: action.replaceAll('/', ':'), check: checks[name] });
    }
    assert.deepEqual(cases.map(item => item.name).sort(), Object.keys(checks).sort());
    assert.deepEqual(Object.fromEntries(cases.map(item => [item.name, item.role])), require('./coverage.json').browser);
    return { cases, head };
}

// Keep Playwright logs, HTML and credentials out of the report.
function diagnostic(error) {
    const location = error.stack?.match(/(?:web_)?browser\.cjs:\d+:\d+/);
    return [error.name, location?.[0]].filter(Boolean).join(' ');
}

async function observe(page, item, denied, head) {
    let status = 0;
    try {
        // Follow the list's own link to each detail page. The outsider has no list.
        const detail = item.name === 'repository/tag' || item.name === 'merge requests/detail';
        if (detail && !denied) {
            await page.locator('main a[href="' + item.path + '"]').first().click();
            await page.waitForURL(base + item.path);
        } else {
            await page.goto(item.path);
        }
        status = await page.evaluate(() => performance.getEntriesByType('navigation')[0].responseStatus);
        assert.equal(status, denied ? 404 : 200);
        assert.equal(page.url(), base + item.path);
        if (denied) {
            assert.match(await page.locator('body').innerText(), /404|not found|could not be found/i);
            const html = await page.content();
            assert.ok(!html.includes(head) && !/Commit 63|file-00\.bin|feature-0[123]|Please review|Review-b|\bstaging\b/.test(html));
            return { outsider: status, hidden: true };
        }
        assert.equal(await page.locator('html').getAttribute('lang'), 'en');
        assert.equal(await page.locator('body').getAttribute('data-page'), item.id);
        assert.ok(await page.evaluate(chunk => performance.getEntriesByType('resource')
            .some(r => new URL(r.name).pathname.includes(chunk) && r.responseStatus === 200), item.chunk));
        await item.check(page.locator('main'));
        return { role: item.role, status, matched: true };
    } catch (error) {
        console.error(item.name, denied ? 'outsider' : item.role, status, diagnostic(error));
        return denied ? { outsider: status, hidden: false } : { role: item.role, status, matched: false };
    }
}

async function main() {
    assert.match(label, /^e7[a-f0-9]{8}$/);
    const project = '/' + credentials.owner.username + '/' + label + '-git';
    const api = '/api/v4/projects/' + encodeURIComponent(project.slice(1));
    const browser = await launch();
    const results = {};
    let suite;
    try {
        for (const role of ['reporter', 'developer', 'outsider']) {
            const page = await login(browser, credentials[role]);
            const denied = role === 'outsider';
            try {
                const access = await page.request.get(api, { maxRedirects: 0 });
                assert.equal(access.status(), denied ? 404 : 200);
                if (!denied) assert.equal((await access.json()).permissions.project_access.access_level, role === 'reporter' ? 20 : 30);
                suite ??= await projectCases(page, project, api);
                for (const item of suite.cases) {
                    if (!denied && item.role !== role) continue;
                    results[item.name] = { ...results[item.name], ...await observe(page, item, denied, suite.head) };
                }
            } finally {
                await logout(page);
            }
        }
        console.log(JSON.stringify(results));
    } finally {
        await browser.close();
    }
}

if (require.main === module) main().catch(error => {
    console.error('E8 browser session failed', diagnostic(error));
    process.exitCode = 1;
});
