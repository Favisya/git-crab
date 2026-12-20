'use strict';

const assert = require('node:assert/strict');
const { mkdirSync, readFileSync } = require('node:fs');
const { join } = require('node:path');
const { parseArgs } = require('node:util');
const { chromium } = require('playwright');
const { assertProjectNavigation, openContext, setLanguage, signIn } = require('./web_routes.cjs');
const { sizes } = require('./web_browser.cjs');

const read = file => JSON.parse(readFileSync(file, 'utf8'));

async function exercise(browser, options, config, role, locale) {
  const { side, output, fixture } = options;
  const guest = role === 'guest';
  const ru = locale === 'ru-RU';
  const root = '/' + fixture.path;
  const context = await openContext(browser, config, locale, 'desktop');
  if (side === 'forge' && locale === 'ru-RU') {
    await context.addCookies([{ name: 'preferred_language', value: 'ru', url: config.base }]);
  }
  const page = await context.newPage();
  const sidebar = page.getByTestId('super-sidebar');
  const breadcrumbs = page.getByTestId('breadcrumb-links');
  const active = sidebar.locator('a[aria-current="page"]:visible');
  let originalLanguage;
  const error = [];
  page.on('pageerror', err => error.push(err.message));
  const capture = name => page.screenshot({
    path: join(output, [role, locale, name].join('-') + '.png'), animations: 'disabled', caret: 'hide',
  });
  async function get(path) {
    const response = await page.request.get('/api/v4/projects/' + encodeURIComponent(fixture.path) + path);
    assert.equal(response.status(), 200, path);
    return response.json();
  }
  async function visit(path, status = 200) {
    const response = await page.goto(root + path);
    assert.equal(response.status(), status, path);
    if (status === 200) await active.first().waitFor();
  }
  async function navigation(expected, crumbs) {
    await active.first().waitFor();
    assert.equal(await sidebar.count(), 1);
    assert.equal(await breadcrumbs.count(), 1);
    assert.equal(await active.count(), 1);
    assert.equal(await active.getAttribute('href'), root + expected);
    assert.deepEqual((await breadcrumbs.locator('li').allInnerTexts()).map(v => v.trim()), crumbs);
    await assertProjectNavigation(page);
    // Removing the elements also removes them from Tab order and the accessibility tree.
    assert.equal(await page.locator('#project > .tabs, #project > .crumb, #project .clone-buttons').count(), 0);
    if (expected) assert.equal(await page.locator('#project > .heading:visible').count(), 0);
  }
  async function check(name, path, status, activePath, trail, title) {
    await visit(path, status);
    if (status === 200) {
      if (name === 'home' && !guest) {
        await page.getByTestId('code-dropdown').waitFor();
        await page.getByTestId('blob-viewer-content').filter({ hasText: /\S/ }).waitFor();
      }
      if (name === 'mr') {
        await page.locator('.gl-animate-skeleton-loader:visible').first().waitFor({ state: 'hidden' });
      }
      await page.waitForFunction(value => document.title === value, title);
      await page.evaluate(() => document.fonts.ready);
      await navigation(activePath, trail);
      if (guest) assert.equal(await sidebar.locator('a[href$="/-/settings/repository"]').count(), 0);
    }
    await capture(name + '-desktop');
    await page.setViewportSize(sizes.mobile);
    await capture(name + '-mobile');
    await page.setViewportSize(sizes.desktop);
  }

  try {
    await signIn(page, config);
    if (side === 'ce') {
      originalLanguage = await page.locator('html').getAttribute('lang');
      if (originalLanguage !== locale.split('-')[0]) await setLanguage(page, locale);
    }
    const project = await get('');
    assert.equal(project.visibility, 'private');
    const { project_access, group_access } = project.permissions;
    assert.equal(Math.max(project_access?.access_level || 0, group_access?.access_level || 0), guest ? 10 : 40);
    const names = project.name_with_namespace.split(' / ');
    assert.ok(names.length >= 3, 'Use a nested namespace');
    const suffix = project.name_with_namespace + ' · ' + (side === 'ce' ? 'GitLab' : 'GitCrab');
    const releases = ru ? 'Релизы' : 'Releases';
    const mr = ru ? 'Запросы на слияние' : 'Merge requests';
    await check('home', '', 200, '', names, suffix);
    const code = page.getByTestId('code-dropdown');
    const fork = page.getByTestId('fork-button');
    if (guest) {
      assert.equal(await code.count(), 0);
      await fork.waitFor();
      assert.ok(await fork.isDisabled());
    } else {
      await fork.waitFor();
      if (await fork.getAttribute('href')) assert.equal(await fork.getAttribute('href'), root + '/-/forks/new');
      assert.ok(await fork.isEnabled());
      await code.getByTestId('base-dropdown-toggle').click();
      assert.equal(await code.locator('#copy-http-url-input').inputValue(), project.http_url_to_repo);
      await page.keyboard.press('Escape');
    }
    const issue = await get('/issues/' + fixture.issue);
    await check('issue', '/-/issues/' + issue.iid, 200, '/-/work_items', [...names, 'Work items', '#' + issue.iid],
      issue.title + ' (#' + issue.iid + ') · Issue · ' + fixture.path);
    const review = guest ? null : await get('/merge_requests/' + fixture.merge_request);
    await check('mr', '/-/merge_requests/' + fixture.merge_request, guest ? 404 : 200,
      '/-/merge_requests', [...names, mr, '!' + fixture.merge_request],
      review?.title + ' (!' + fixture.merge_request + ') · ' + mr + ' · ' + suffix);
    const settings = '/-/settings/repository';
    await check('settings', settings, guest ? 404 : 200, settings,
      [...names, ru ? 'Настройки репозитория' : 'Repository settings'],
      (ru ? 'Репозиторий · Настройки' : 'Repository · Settings') + ' · ' + suffix);
    // #300 covers Guest access to release metadata without granting repository access.
    const releasePath = '/-/releases';
    await check('releases', releasePath, guest && side === 'forge' ? 404 : 200, releasePath,
      [...names, releases], releases + ' · ' + suffix);
    if (!guest) {
      const collapse = page.getByTestId('super-sidebar-collapse-button');
      await collapse.click();
      await page.locator('.super-sidebar-is-icon-only').first().waitFor();
      await collapse.click();
      await active.waitFor();
      await page.setViewportSize(sizes.mobile);
      const toggle = page.locator('header [aria-controls="super-sidebar"], header [data-testid="super-sidebar-toggle-button"]').first();
      await toggle.click();
      await active.waitFor();
      await capture('releases-mobile-open');
      await page.keyboard.press('Escape');
      await page.locator('[data-testid="super-sidebar"][inert]').waitFor({ state: 'attached' });
      await toggle.click();
      await sidebar.locator('a[href="' + root + '"]:visible').first().click();
      await page.waitForURL(url => url.pathname === root);
      await page.setViewportSize(sizes.desktop);
      await navigation('', names);
      await page.goBack();
      await navigation(releasePath, [...names, releases]);
      await page.goForward();
      await navigation('', names);
      if (side === 'forge') {
        await visit('?view=releases');
        await page.locator('#releases-view').waitFor();
        await navigation(releasePath, [...names, releases]);
      }
    }
    context.assertClean();
    assert.deepEqual(error, []);
    console.log('PASS', side, role, locale);
  } catch (failure) {
    console.error(side, role, locale, new URL(page.url()).pathname, await page.title());
    throw failure;
  } finally {
    if (originalLanguage && originalLanguage !== locale.split('-')[0]) {
      await page.goto(root);
      await setLanguage(page, originalLanguage);
    }
    await context.close();
  }
}

async function main() {
  const { values } = parseArgs({ options: Object.fromEntries(
    ['maintainer', 'guest', 'fixture', 'side', 'output'].map(key => [key, { type: 'string' }]),
  ) });
  assert.ok(['ce', 'forge'].includes(values.side));
  const options = { ...values, fixture: read(values.fixture) };
  mkdirSync(options.output, { recursive: true });
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM });
  try {
    for (const role of ['maintainer', 'guest']) {
      const account = read(options[role]);
      for (const locale of ['ru-RU', 'en-US']) await exercise(browser, options, account, role, locale);
    }
  } finally {
    await browser.close();
  }
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
