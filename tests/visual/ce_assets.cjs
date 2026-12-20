'use strict';

// Run only on a disposable visual or E8 fixture user. This changes and restores its bio.
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { randomUUID } = require('node:crypto');
const { chromium } = require('playwright');
const { page_entries: entries } = require('../../src/stock_ce_assets/ce-19.6.2.json');
const { openContext, signIn } = require('./web_browser.cjs');

async function checkPage(page, path, id) {
  const response = await page.goto(path);
  assert.equal(response.status(), 200);
  assert.equal(await page.locator('body').getAttribute('data-page'), id, 'unexpected page or fallback');
  const chunks = entries['pages.' + id.replaceAll(':', '.')];
  const loaded = await page.evaluate(() => performance.getEntriesByType('resource')
    .filter(r => r.initiatorType === 'script' && r.responseStatus === 200)
    .map(r => new URL(r.name).pathname));
  for (const chunk of chunks) assert.ok(loaded.includes(chunk), 'missing entry ' + chunk);
  return chunks;
}

async function checkDirectory(page, path, id, entry, project) {
  const operation = id.includes('groups') ? '/groups.json' : '/api/graphql';
  const [response, data] = await Promise.all([
    page.goto(path),
    page.waitForResponse(r => new URL(r.url()).pathname.endsWith(operation) &&
      (operation !== '/api/graphql' || r.request().postData()?.includes(project ? 'getYourWorkProjects' : 'exploreProjects'))),
  ]);
  assert.equal(response.status(), 200);
  assert.equal(data.status(), 200);
  assert.equal((await data.json()).errors, undefined, 'directory query was rejected');
  assert.equal(await page.locator('body').getAttribute('data-page'), id);
  const resources = await page.evaluate(() => performance.getEntriesByType('resource')
    .map(r => new URL(r.name).pathname));
  assert.ok(resources.some(url => url.startsWith('/assets/webpack/' + entry + '.')));
  for (const local of ['app.js', 'dashboard.js', 'shell/shell.js']) {
    assert.ok(!resources.includes('/assets/' + local));
  }
  const main = page.locator('main');
  if (project) await main.getByRole('link').filter({ hasText: project }).first().waitFor();
  await main.getByTestId('filtered-search-term-input').first().waitFor();
}

async function checkProfile(page, observeStatus = () => {}) {
  const path = '/-/user_settings/profile';
  const chunks = await checkPage(page, path, 'user_settings:profiles:show');
  const bio = page.locator('main [name="user[bio]"]');
  const original = await bio.inputValue();
  const readBio = async () => {
    const response = await page.request.get('/api/v4/user', { maxRedirects: 0 });
    observeStatus(response.status());
    assert.equal(response.status(), 200);
    return (await response.json()).bio || '';
  };
  assert.equal(await readBio(), original);
  async function save(value) {
    await bio.fill(value);
    const [response] = await Promise.all([
      page.waitForResponse(r => new URL(r.url()).pathname === path &&
        ['POST', 'PUT', 'PATCH'].includes(r.request().method())),
      page.getByRole('button', { name: 'Update profile settings' }).click(),
    ]);
    assert.ok([200, 302, 303].includes(response.status()), 'save failed ' + response.status());
    assert.equal(await readBio(), value);
  }
  try {
    await save('Standalone check ' + randomUUID());
  } finally {
    await checkPage(page, path, 'user_settings:profiles:show');
    await save(original);
  }
  return { chunks, bioUpdatedAndRestored: true };
}

async function checkReadme(page, project) {
  const chunks = await checkPage(page, project + '/-/blob/main/README.md', 'projects:blob:show');
  await page.getByTestId('simple-blob-viewer-button').click();
  await page.locator('main').getByText('# Interface parity', { exact: true }).first().waitFor();
  await page.getByTestId('rich-blob-viewer-button').click();
  await page.locator('main').getByRole('heading', { level: 1 }).filter({ hasText: /^Interface parity$/ }).waitFor();
  return { chunks, sourceAndRendered: true };
}

async function run() {
  const config = JSON.parse(readFileSync(process.argv[2], 'utf8'));
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM || '/usr/bin/chromium' });
  try {
    const context = await openContext(browser, config, 'en-US', 'desktop');
    const origins = new Set();
    context.on('request', request => origins.add(new URL(request.url()).origin));
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.goto('/users/sign_in');
    await page.getByTestId('sign-in-button').waitFor();
    assert.equal(await page.locator('script[src*="/webpack/pages.sessions.new."]').count(), 1);
    if (process.env.FORGE_BRAND_LOGO) {
      const logo = page.locator('img.brand');
      assert.equal(await logo.getAttribute('src'), '/assets/brand/logo.png', 'sign-in replaced the operator logo');
      assert.ok(await logo.evaluate(img => img.complete && img.naturalWidth > 0));
    }
    await checkDirectory(page, '/explore/projects', 'explore:projects:index', 'pages.explore.projects');
    await checkDirectory(page, '/explore/groups', 'explore:groups:index', 'pages.explore.groups');
    await signIn(page, config);
    await checkDirectory(page, '/dashboard/projects/member', 'dashboard:projects:index',
      'pages.dashboard.projects', 'interface-parity');
    await checkDirectory(page, '/dashboard/groups', 'dashboard:groups:index', 'pages.dashboard.groups.index');
    assert.deepEqual(errors, [], 'Uncaught browser errors');

    const repository = await checkReadme(page, '/' + config.username + '/interface-parity');
    const profile = await checkProfile(page);
    context.assertClean();
    console.log(JSON.stringify({ chromium: browser.version(), origins: [...origins],
      repository, profile }));
  } finally {
    await browser.close();
  }
}

module.exports = { checkProfile, checkReadme };
if (require.main === module) run().catch(error => { console.error(error); process.exitCode = 1; });
