'use strict';

const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { readFileSync } = require('node:fs');
const { dirname, join } = require('node:path');
const { createHash, X509Certificate } = require('node:crypto');
const { chromium } = require('playwright');
const { openContext } = require('../../tests/visual/web_browser.cjs');
const { accountPages } = require('./account-pages.cjs');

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

async function openPage(browser) {
    const ctx = await openContext(browser, { base }, 'en-US', 'desktop');
    try {
        await ctx.addInitScript(() => {
            if (location.pathname !== '/-/snippets/new') return;
            window.blockedSnippetAssets = [];
            window.addEventListener('securitypolicyviolation', event => {
                if (event.disposition === 'enforce') window.blockedSnippetAssets.push(event.effectiveDirective);
            });
        });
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
        return await ctx.newPage();
    } catch (error) {
        await ctx.close();
        throw error;
    }
}

async function login(browser, actor) {
    const page = await openPage(browser);
    try {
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
        await page.context().close();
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
    const account = await accountPages(base, label, project, credentials.developer);
    const snippets = await page.request.get(api + '/snippets', { maxRedirects: 0 });
    assert.equal(snippets.status(), 200);
    const examples = (await snippets.json()).filter(row => row.title === 'Example');
    assert.ok(examples.length > 0 && examples.every(row => Number.isSafeInteger(row.id) && row.id > 0));
    const snippet = Math.max(...examples.map(row => row.id));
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
    const snippetEditor = async main => {
        await main.getByText('New snippet', { exact: true }).first().waitFor();
        const title = main.locator('input[name="title"], input[data-testid="snippet-title-input-field"]')
            .filter({ visible: true });
        await title.waitFor();
        assert.ok(await title.isEditable());
        await main.getByText(/^Add (another )?file\b/).first().waitFor();
        await main.getByRole('button', { name: /^(Create|Save) snippet$/ }).waitFor();
    };
    const checks = {
        ...account.checks,
        'repository/home': async main => {
            await link(main, 'commits/main', '64 Commits').waitFor();
            await link(main, 'branches', '32 Branches').waitFor();
            await file(main);
        },
        'repository/tree': async main => {
            await file(main);
            await commit(main);
        },
        'repository/binary or oversized': async main => {
            await main.getByText('file-00.bin', { exact: true }).first().waitFor();
            await main.getByText(/8(?:\.00)? KiB/).first().waitFor();
            await main.getByText(/Download (?:the file to view it|\(8\.00 KiB\))/).first().waitFor();
            const download = main.locator('a[download][href*="file-00.bin"], a[href*="/-/raw/main/file-00.bin"]')
                .filter({ visible: true }).first();
            await download.waitFor();
            const url = new URL(await download.getAttribute('href'), base);
            assert.equal(url.origin, base);
            const file = await main.page().request.get(url.href, { maxRedirects: 0 });
            assert.equal(file.status(), 200);
            assert.deepEqual(await file.body(), execFileSync('git', ['-C', repo, 'show', 'main:file-00.bin']));
        },
        'repository/new': async main => {
            await main.getByText('New file', { exact: true }).first().waitFor();
            const name = main.locator('input[name="file_name"], input[data-testid="file-name-field"]')
                .filter({ visible: true });
            await name.waitFor();
            assert.ok(await name.isEditable());
            assert.equal(await name.inputValue(), '');
            await main.getByTestId('blob-edit-header-commit-button').waitFor();
        },
        'repository/commit': async main => {
            await main.getByText('Commit 63', { exact: true }).first().waitFor();
            await link(main, 'tree/' + head, 'Browse files').waitFor();
            await main.getByText(/file-63\.bin/).first().waitFor();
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
        'repository/comparison result': async main => {
            await commit(main);
            await main.getByRole('link', { name: 'Commit 62', exact: true }).first().waitFor();
            for (const name of ['file-62.bin', 'file-63.bin']) {
                await main.getByText(name, { exact: true }).first().waitFor();
            }
        },
        'forks/list': async main => {
            await main.getByText(/^0 forks\b/).waitFor();
            await main.page().locator('a[href="' + project + '/-/forks/new"]')
                .filter({ hasText: /^\s*Fork\s*$/ }).waitFor();
            const forks = await main.page().request.get(api + '/forks', { maxRedirects: 0 });
            assert.equal(forks.status(), 200);
            assert.deepEqual(await forks.json(), []);
        },
        'forks/create': async main => {
            const slug = main.getByLabel('Project slug');
            await slug.waitFor();
            assert.ok(await slug.isEditable());
            assert.equal(await slug.inputValue(), label + '-git');
            await slug.fill(label + '-copy');
            assert.equal(await slug.inputValue(), label + '-copy');
            await main.getByRole('button', { name: 'Fork project', exact: true }).waitFor();
            await main.locator('a[href="' + project + '"]').filter({ hasText: 'Cancel' }).waitFor();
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
        'merge requests/create': async main => {
            await main.getByRole('button', { name: 'main', exact: true }).first().waitFor();
            await main.getByText('Select a branch to compare', { exact: true }).waitFor();
            await main.getByRole('button', { name: 'Select source branch' }).click();
            const branch = 'feature-04';
            await main.page().getByText(branch, { exact: true }).filter({ visible: true }).first().click();
            await main.getByRole('button', { name: branch, exact: true }).waitFor();
            const compare = main.getByRole('button', { name: 'Compare branches and continue' });
            await compare.waitFor();
            assert.ok(await compare.isEnabled());
        },
        'merge requests/edit': async main => {
            const field = main.locator('input[name="title"]:visible, input[name="merge_request[title]"]:visible');
            await field.waitFor();
            assert.ok(await field.isEditable());
            assert.equal(await field.inputValue(), title);
            await main.getByText(source, { exact: true }).first().waitFor();
            await main.getByRole('button', { name: 'Save changes', exact: true }).waitFor();
        },
        'pipelines/list': async main => {
            await main.getByText('Pipelines', { exact: true }).filter({ visible: true }).first().waitFor();
            await main.getByText(/not currently set up to run pipelines/).waitFor();
        },
        'pipelines/run': async main => {
            await main.locator('button').filter({ hasText: /^\s*main\s*$/ }).first().waitFor();
            await main.getByTestId('pipeline-form-ci-variable-key-field').waitFor();
            await main.getByTestId('pipeline-form-ci-variable-value-field').waitFor();
            await main.getByTestId('run-pipeline-button').waitFor();
        },
        'schedules/list': async main => {
            await main.getByText('Pipeline schedules', { exact: true }).first().waitFor();
            await link(main, 'pipeline_schedules/new', /Create a new pipeline schedule/).waitFor();
        },
        'schedules/create': async main => {
            const description = main.getByTestId('schedule-description');
            await description.waitFor();
            assert.ok(await description.isEditable());
            await main.locator('button').filter({ hasText: /^\s*main\s*$/ }).first().waitFor();
            await main.getByTestId('schedule-submit-button').waitFor();
        },
        'environments/list': async main => {
            await link(main, 'environments/' + envId, environment).waitFor();
            await main.getByText('There are no deployments for this environment yet.').first().waitFor();
        },
        'environments/detail': async main => {
            await main.getByText(environment, { exact: true }).first().waitFor();
            await main.getByText(/Deployment history/).first().waitFor();
            await main.getByText('No deployment history', { exact: true }).waitFor();
        },
        'environments/create': environmentForm(false),
        'environments/edit': environmentForm(true),
        'errors/denied': async body => {
            assert.match(await body.innerText(), /^(?:404: Page not found|Not found)\b/i);
            assert.equal(await body.locator('a[href^="/admin"], form[action^="/admin"]').count(), 0);
            assert.doesNotMatch(await body.innerText(), /Recent administrative changes|Admin area/i);
        },
        'snippets/personal': async main => {
            await main.locator('a[href$="/-/snippets/new"]').filter({ hasText: 'New snippet' }).waitFor();
            await link(main, 'snippets/' + snippet, 'Example').waitFor();
        },
        'snippets/create': async main => {
            await snippetEditor(main);
            // A working title input does not prove the editor's lazy chunks loaded.
            const file = main.getByTestId('file-holder-container').first();
            const name = file.locator('input.js-snippet-file-name');
            await name.fill('sample.py');
            const editor = file.locator('.monaco-editor');
            const input = editor.locator('textarea').first();
            await input.focus();
            await input.pressSequentially('sample');
            const line = editor.locator('.view-lines .view-line').filter({ hasText: 'sample' });
            await line.waitFor();
            assert.deepEqual(await main.page().evaluate(() => window.blockedSnippetAssets), []);
            await input.press('Control+z');
            await line.waitFor({ state: 'hidden' });
            await name.fill('');
        },
        'snippets/project': async main => {
            await main.getByText('Snippets', { exact: true }).first().waitFor();
            await main.getByText('Example', { exact: true }).first().waitFor();
            await main.getByText(credentials.owner.username, { exact: false }).first().waitFor();
        },
        'snippets/project show': async main => {
            await main.getByText('Example', { exact: true }).first().waitFor();
            await main.getByText('demo.txt', { exact: true }).first().waitFor();
            await main.getByText('example', { exact: true }).first().waitFor();
        },
        'snippets/project create': async main => snippetEditor(main),
    };

    // Bind each assertion to the registered URL, CE page identity, entry and role.
    const inventory = join(__dirname, '../../tests/fixtures/ce-19.6.2/ce-web-routes.tsv');
    const rows = readFileSync(inventory, 'utf8').trimEnd().split('\n').slice(1);
    const ids = { repository: tag, 'merge requests': iid, environments: envId, account: account.key, snippets: snippet };
    const cases = [];
    for (const row of rows) {
        const [family, state, pattern, , role, action, , entry, , , kind] = row.split('\t');
        const name = family + '/' + state;
        if (!Object.hasOwn(checks, name)) continue;
        assert.ok(['local', 'component', 'upstream'].includes(kind));
        assert.ok(['anonymous', 'reporter', 'developer', 'self', 'member'].includes(role));
        const path = pattern.replace('/P', project)
            .replace('*id', state === 'binary or oversized' ? 'main/file-00.bin' : 'main')
            .replace(':id', state === 'commit' ? head : ids[family])
            .replace(':from...:to', 'feature-02...main');
        const chunk = '/pages.' + (entry === '=' ? action : entry).replaceAll('/', '.') + '.';
        const renderer = kind === 'upstream' ? undefined : kind;
        const personal = role === 'self' || role === 'member';
        // The Reporter neither authored a review nor received a reminder in either round.
        const emptyInbox = name === 'personal/todos' || name === 'personal/assigned MRs';
        const actor = emptyInbox ? 'reporter' : role === 'self' ? 'developer' : role === 'member' ? 'owner' : role;
        cases.push({ name, path, actor, personal, role, renderer, chunk, id: action.replaceAll('/', ':'), check: checks[name] });
    }
    assert.deepEqual(cases.map(item => item.name).sort(), Object.keys(checks).sort());
    assert.deepEqual(Object.fromEntries(cases.map(({name, role, renderer}) =>
        [name, renderer ? { role, renderer } : role])), require('./coverage.json').browser);
    return { cases, head };
}

// Keep Playwright logs, HTML and credentials out of the report.
function diagnostic(error) {
    const location = error.stack?.match(/(?:(?:web_)?browser|account-pages)\.cjs:\d+:\d+/);
    return [error.name, location?.[0]].filter(Boolean).join(' ');
}

async function observe(page, item, denied, head) {
    let status = 0;
    try {
        // Follow the list's own link to each detail page. The outsider has no list.
        const detail = ['repository/tag', 'merge requests/detail', 'account/SSH detail'].includes(item.name);
        if (!denied && item.name === 'forks/create') {
            await page.locator('a[href="' + item.path + '"]').filter({ hasText: /^\s*Fork\s*$/ }).click();
            await page.waitForURL(base + item.path);
        } else if (detail && !denied) {
            await page.locator('main a[href="' + item.path + '"]').first().click();
            await page.waitForURL(base + item.path);
        } else {
            await page.goto(item.path);
        }
        status = await page.evaluate(() => performance.getEntriesByType('navigation')[0].responseStatus);
        const adminDenied = item.name === 'errors/denied';
        assert.equal(status, denied || adminDenied ? 404 : 200);
        // These views set their initial tab and filters through history.replaceState.
        const url = new URL(page.url());
        if (!denied && ['environments/detail', 'personal/assigned issues'].includes(item.name)) {
            assert.equal(url.origin, base);
            assert.equal(url.pathname.replace(/\/$/, ''), item.path);
        } else if (item.name.startsWith('explore/')) {
            await page.waitForURL(base + item.path + '/active');
        } else {
            assert.equal(page.url(), base + item.path);
        }
        if (denied) {
            assert.match(await page.locator('body').innerText(), /404|not found|could not be found/i);
            const html = await page.content();
            assert.ok(!html.includes(head) && !/Commit 63|file-00\.bin|feature-0[123]|Please review|Review-b|\bstaging\b/.test(html));
            return { outsider: status, hidden: true };
        }
        // CE uses the standalone error layout, without main or data-page.
        if (adminDenied) {
            await item.check(page.locator('body'));
            return { role: item.role, status, matched: true, renderer: item.renderer };
        }
        assert.equal(await page.locator('html').getAttribute('lang'), 'en');
        if (process.env.E7_SIDE === 'ce' || !item.renderer || item.name.startsWith('account/')) {
            assert.equal(await page.locator('body').getAttribute('data-page'), item.id);
        }
        if (!item.renderer) {
            assert.ok(await page.evaluate(chunk => performance.getEntriesByType('resource')
                .some(r => new URL(r.name).pathname.includes(chunk) && r.responseStatus === 200), item.chunk));
        }
        await item.check(page.locator('main'));
        return { role: item.role, status, matched: true, renderer: item.renderer };
    } catch (error) {
        console.error(item.name, denied ? 'outsider' : item.role, status, diagnostic(error));
        return denied ? { outsider: status, hidden: false } : { role: item.role, status, matched: false };
    }
}

async function publicPages(browser, suite, results) {
    const page = await openPage(browser);
    try {
        for (const item of suite.cases) {
            if (item.actor !== 'anonymous' && item.name !== 'personal/help') continue;
            const result = await observe(page, item, false, suite.head);
            const user = await page.request.get('/api/v4/user', { maxRedirects: 0 });
            assert.equal(user.status(), 401);
            const html = await page.content();
            const hidden = !html.includes(label) && !html.includes(suite.head);
            if (item.actor === 'anonymous') {
                results[item.name] = { ...result, session: user.status(), hidden };
            } else {
                // Help is also public. Check both copies of the same controls.
                results[item.name].anonymous = result.status;
                results[item.name].hidden = result.matched && hidden;
            }
        }
        page.context().assertClean();
    } finally {
        await page.context().close();
    }
}

// A signed-in outsider has a profile of their own. Use a separate request
// without cookies to prove that these pages are inaccessible before login.
async function beforeLogin(item) {
    let anonymous = 0;
    try {
        const response = await fetch(base + item.path, {
            headers: { Accept: 'text/html' }, redirect: 'manual', signal: AbortSignal.timeout(30000),
        });
        anonymous = response.status;
        await response.body?.cancel();
        assert.equal(anonymous, 302);
        const target = new URL(response.headers.get('location'), base);
        assert.equal(target.origin, base);
        assert.equal(target.pathname, '/users/sign_in');
        return { anonymous, hidden: true };
    } catch (error) {
        console.error(item.name, 'anonymous', anonymous, diagnostic(error));
        return { anonymous, hidden: false };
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
        for (const role of ['reporter', 'developer', 'owner', 'outsider']) {
            const page = await login(browser, credentials[role]);
            const denied = role === 'outsider';
            try {
                const access = await page.request.get(api, { maxRedirects: 0 });
                assert.equal(access.status(), denied ? 404 : 200);
                if (!denied) {
                    const metadata = await access.json();
                    assert.equal('/' + metadata.path_with_namespace, project);
                    assert.equal(metadata.permissions.project_access.access_level, { reporter: 20, developer: 30, owner: 50 }[role]);
                }
                suite ??= await projectCases(page, project, api);
                for (const item of suite.cases) {
                    if (item.actor === 'anonymous' || (denied && item.name === 'personal/help')) continue;
                    if (!denied && item.actor !== role) continue;
                    const observation = denied && item.personal
                        ? await beforeLogin(item)
                        : await observe(page, item, denied, suite.head);
                    results[item.name] = { ...results[item.name], ...observation };
                }
            } finally {
                await logout(page);
            }
        }
        await publicPages(browser, suite, results);
        console.log(JSON.stringify(results));
    } finally {
        await browser.close();
    }
}

if (require.main === module) main().catch(error => {
    console.error('E8 browser session failed', diagnostic(error));
    process.exitCode = 1;
});
