'use strict';

// Same fixture, viewport, session check and lossless capture format as capture.py.
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const { readFileSync, writeFileSync, mkdirSync } = require('node:fs');
const { join } = require('node:path');
const { parseArgs } = require('node:util');
const { chromium } = require('playwright');
const { PNG } = require('pngjs');
const { openContext, signIn, sizes } = require('./web_browser.cjs');
const gaps = require('./web_gaps.json');

const revision = '1d622aeef067af01274e9569ac3760c8c15c7e1d';
const read = file => JSON.parse(readFileSync(file, 'utf8'));
const release = { name: 'Interface release', tag_name: 'interface-v1', description: 'Release notes for the interface fixture.' };
const edit = '/-/user_settings/profile';
const exists = (page, selector) => page.locator(selector).count();

async function assertProjectNavigation(page) {
  const duplicate = page.locator('#project > .tabs, #project > .heading .clone-buttons');
  assert.equal(await duplicate.filter({ visible: true }).count(), 0, 'duplicate-project-navigation');
  assert.equal(await duplicate.locator('a:visible,button:visible').count(), 0, 'duplicate-project-navigation');
}

module.exports = { assertProjectNavigation, openContext, signIn, setLanguage };

// CE uses the signed-in user's preference, even after changing Chromium's locale.
async function setLanguage(page, locale) {
  const preferred_language = locale.split('-')[0];
  const response = await page.request.put('/-/profile/preferences', {
    headers: { 'X-CSRF-Token': await page.locator('meta[name=csrf-token]').getAttribute('content') },
    data: { user: { preferred_language } }, maxRedirects: 0,
  });
  assert.equal(response.status(), 200, 'CE user language');
}

async function record(page, report, output, viewport, name, entry, differences) {
  await page.evaluate(() => document.fonts.ready);
  const status = await page.evaluate(() => performance.getEntriesByType('navigation')[0].responseStatus);
  assert.equal(status, 200, name);
  const image = viewport + '-' + name + '.png';
  const png = await page.screenshot({ animations: 'disabled', caret: 'hide', path: join(output, image) });
  const { data } = PNG.sync.read(png);
  const rgb = Buffer.alloc(data.length / 4 * 3);
  for (let src = 0, dst = 0; src < data.length; src += 4) {
    rgb[dst++] = data[src];
    rgb[dst++] = data[src + 1];
    rgb[dst++] = data[src + 2];
  }
  const url = new URL(page.url());
  const destination = url.pathname + url.search;
  report.results.push({
    viewport, page: name, entry, status, destination, image,
    rgb_sha256: createHash('sha256').update(rgb).digest('hex'),
    result: differences.length ? 'known-difference' : 'observed',
    differences: [...new Set(differences)], lang: await page.locator('html').getAttribute('lang'),
    page_id: await page.locator('body').getAttribute('data-page'),
    controls: await page.locator('main').ariaSnapshot(),
  });
}

async function requireEntry(page, entry) {
  const pageId = entry.replaceAll('.', ':');
  assert.equal(await page.locator('body').getAttribute('data-page'), pageId, 'unexpected page or fallback');
  assert.ok(await page.evaluate(name => performance.getEntriesByType('resource')
    .some(r => new URL(r.name).pathname.includes('/pages.' + name + '.') && r.responseStatus === 200), entry),
  'missing entry pages.' + entry);
}

async function checkEditor(page, account) {
  await requireEntry(page, 'user_settings.profiles.show');
  const field = page.locator('main [name="user[name]"]');
  await field.waitFor();
  assert.equal(await field.inputValue(), account.name);
  assert.ok(await field.isEditable());
}

async function checkUser(page, account, gap) {
  if (await exists(page, '#profile')) {
    await page.locator('#profile-username').getByText('@' + account.username, { exact: true }).waitFor();
    assert.equal(await page.locator('#profile-name').innerText(), account.name);
    assert.equal(await page.locator('#profile-id').innerText(), String(account.id));
    gap('legacy-profile');
    return;
  }
  await requireEntry(page, 'users.show');
  const header = page.getByTestId('user-profile-header');
  await header.waitFor();
  assert.ok((await header.innerText()).includes('@' + account.username));
  const content = page.locator('.user-profile-content #js-legacy-tabs-container');
  await content.waitFor();
  await content.locator('.projects-block a[href$="/interface-parity"]').first().waitFor();
  await content.locator('.gl-animate-skeleton-loader:visible, .gl-skeleton-loader:visible, .gl-spinner:visible')
    .first().waitFor({ state: 'hidden' });
  const action = page.locator('.cover-controls').getByRole('link').and(page.locator('a[href="' + edit + '"]'));
  await action.waitFor();
  assert.ok(await action.innerText());
}

async function checkReleases(page, state, gap, legacy = false) {
  const local = await exists(page, '#releases-view');
  if (state === 'empty') {
    await page.locator(local ? '#releases-empty' : 'main .gl-empty-state').waitFor();
    assert.equal(await page.locator('#release-list li, [data-testid="release-block"]').count(), 0);
  } else {
    await page.getByRole('link', { name: release.name, exact: true }).waitFor();
    if (!local) await page.getByTestId('release-block').waitFor();
  }
  if (!legacy) {
    await page.getByRole('link', { name: /.+/ }).and(page.locator('main a[href$="/releases/new"]')).waitFor();
  }
  if (local) gap(state === 'empty' ? 'legacy-empty-list' : 'legacy-release-list');
  else await requireEntry(page, 'projects.releases.index');
}

async function checkDestination(page, state, gap) {
  if (state === 'empty') {
    if (await exists(page, '#release-create-form')) {
      await page.locator('#release-create-form').waitFor();
      assert.ok(await page.locator('#release-create-form input[name=tag_name]').isEditable());
      gap('legacy-release-create');
    } else {
      await requireEntry(page, 'projects.releases.new');
      await page.locator('input#release-title').waitFor();
      await page.getByTestId('submit-button').waitFor();
    }
  } else {
    const local = await exists(page, '#release-view');
    const notes = page.locator(local ? '#release-description' : '[data-testid="release-description"]');
    await notes.waitFor();
    assert.equal((await notes.innerText()).trim(), release.description);
    if (local) gap('legacy-release-detail');
    else await requireEntry(page, 'projects.releases.show');
  }
}

async function verifyFixture(ctx, config, fixture, state) {
  assert.equal(fixture.path, config.username + '/interface-parity');
  const path = '/api/v4/projects/' + encodeURIComponent(fixture.path);
  const options = { headers: { 'PRIVATE-TOKEN': config.token }, maxRedirects: 0 };
  const get = async suffix => {
    const response = await ctx.request.get(path + suffix, options);
    assert.equal(response.status(), 200, 'Fixture API ' + suffix);
    return response.json();
  };
  const project = await get('');
  assert.equal(project.visibility, 'private');
  assert.equal(project.path_with_namespace, fixture.path);
  assert.equal(project.description, 'A small project for comparing the repository interface.');
  assert.equal((await get('/repository/branches/main')).commit.id, fixture.head);
  const releases = await get('/releases');
  if (state === 'profile') return;
  if (state === 'empty') return assert.equal(releases.length, 0, 'Use a fresh visual fixture');
  if (!releases.length) {
    const response = await ctx.request.post(path + '/releases', { ...options, data: { ...release, ref: fixture.head } });
    assert.equal(response.status(), 201, 'Could not create fixture release');
  }
  const [created, ...rest] = await get('/releases');
  assert.equal(rest.length, 0);
  for (const [field, value] of Object.entries(release)) assert.equal(created[field], value);
  assert.equal(created.commit.id, fixture.head);
}

async function scenario(browser, options, report, size) {
  const { config, fixture, side, locale, state, output, inject } = options;
  const ctx = await openContext(browser, config, locale, size);
  if (side === 'forge' && locale === 'ru-RU') {
    await ctx.addCookies([{ name: 'preferred_language', value: 'ru', url: config.base }]);
  }
  const page = await ctx.newPage();
  const project = '/' + fixture.path;
  const path = project + '/-/releases';
  const user = '/' + config.username;
  const direct = async url => assert.equal((await page.goto(url)).status(), 200, url);
  let differences = [];
  function gap(name) {
    assert.ok(side === 'forge' && Object.hasOwn(gaps, name), 'unexpected difference ' + name);
    differences.push(name);
  }
  async function capture(name, entry) {
    if (name.startsWith('release')) {
      assert.equal(await page.getByTestId('super-sidebar').count(), 1);
      try {
        await assertProjectNavigation(page);
      } catch (error) {
        if (error.code !== 'ERR_ASSERTION') throw error;
        gap('duplicate-project-navigation');
      }
    }
    const lang = await page.locator('html').getAttribute('lang');
    if (name === 'denied') {
      if (lang === 'ru' && locale === 'ru-RU' && side === 'forge') gap('russian-private-redirect');
      else assert.equal(lang, 'en', 'CE private project redirect language');
    } else if (lang === 'ru' && locale === 'en-US' && differences.some(code => code.startsWith('legacy-')))
      gap('russian-legacy-page-in-english');
    else assert.equal(lang?.split('-')[0], locale.split('-')[0], 'locale mismatch');
    await record(page, report, output, size, name, entry, differences);
    differences = [];
    ctx.assertClean();
  }

  try {
    if (size === 'desktop' && !inject) await verifyFixture(ctx, config, fixture, state);
    await direct(path);
    assert.equal(new URL(page.url()).pathname, '/users/sign_in');
    await page.getByTestId('sign-in-button').waitFor();
    assert.ok(!(await page.locator('body').innerText()).includes(release.name));
    const api = await page.request.get('/api/v4/projects/' + encodeURIComponent(fixture.path) + '/releases');
    assert.ok([401, 403, 404].includes(api.status()), 'private release data leak');
    await capture('denied', path);

    await signIn(page, config);
    const account = await (await page.request.get('/api/v4/user')).json();
    if (side === 'ce') await setLanguage(page, locale);
    if (state !== 'populated') {
      if (inject) {
        assert.equal(side, 'forge');
        await page.route('**' + edit, async route => {
          const response = await page.request.get('/?profile=me');
          assert.equal(response.status(), 200);
          await route.fulfill({ response });
        });
      }
      await direct(edit);
      await checkEditor(page, account);
      const avatar = page.getByRole('heading', { name: 'Public avatar', exact: true });
      if (locale === 'ru-RU' && await avatar.isVisible()) gap('english-editor-in-russian');
      else if (locale === 'ru-RU') await page.getByRole('heading', { name: 'Фотография профиля', exact: true }).waitFor();
      else await avatar.waitFor();
      await capture('edit-profile', edit);

      // Chromium rejects navigation to Forge's empty HTTP 405 response.
      const canonical = await page.request.get(user, { maxRedirects: 0 });
      const missing = side === 'forge' && canonical.status() === 405;
      if (missing) gap('profile-url-405');
      else assert.equal(canonical.status(), 200);
      const profile = missing ? '/?profile=me' : user;
      await direct(profile);
      await checkUser(page, account, gap);
      await capture('profile', user);
      await page.reload();
      await checkUser(page, account, gap);
      if (side === 'forge') {
        await direct('/?profile=me');
        await checkUser(page, account, gap);
      }
      await capture('profile-reload', user);
      if (state === 'profile') return;
    }

    await direct(path);
    await checkReleases(page, state, gap);
    await capture('releases', path);
    if (state === 'empty') {
      await page.getByTestId('user-menu-toggle').click();
      await page.getByTestId('user-profile-link').click();
      await page.waitForURL(url => url.pathname === user || url.searchParams.get('profile') === 'me');
      await checkUser(page, account, gap);
      await capture('profile-menu', user);
      await page.goBack();
      await checkReleases(page, state, gap);
    }

    const action = state === 'empty' ? page.getByRole('link').and(page.locator('main a[href$="/releases/new"]'))
      : page.getByRole('link', { name: release.name, exact: true });
    const target = path + '/' + (state === 'empty' ? 'new' : release.tag_name);
    await action.click();
    await page.waitForURL(url => url.pathname === target);
    await checkDestination(page, state, gap);
    await capture(state === 'empty' ? 'release-new' : 'release-detail', target);
    await page.goBack();
    await checkReleases(page, state, gap);
    await capture('releases-back', path);
    await page.goForward();
    await checkDestination(page, state, gap);
    await capture('release-forward', target);
    await direct(path);
    await page.reload();
    await checkReleases(page, state, gap);
    if (side === 'forge') {
      await direct(project + '?view=releases');
      await checkReleases(page, state, gap, true);
    }
    await capture('releases-reload', path);
    ctx.assertClean();
  } finally {
    await ctx.close();
  }
}

async function main() {
  const { values } = parseArgs({ options: {
    side: { type: 'string' }, config: { type: 'string' }, fixture: { type: 'string' },
    output: { type: 'string' }, revision: { type: 'string' }, locale: { type: 'string' },
    state: { type: 'string' }, inject: { type: 'boolean' }, strict: { type: 'boolean' },
  } });
  const { side, locale, output, state } = values;
  assert.ok(['forge', 'ce'].includes(side) && ['en-US', 'ru-RU'].includes(locale));
  assert.ok(['empty', 'populated', 'profile'].includes(state));
  if (values.inject) assert.ok(side === 'forge' && state === 'empty');
  if (side === 'ce') assert.equal(values.revision, revision);
  assert.match(values.revision, /^[0-9a-f]{40}$/);
  const config = read(values.config);
  const fixture = read(values.fixture);
  mkdirSync(output, { mode: 0o700 });
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM });
  const report = {
    side, revision: values.revision, fixture, account: config.username, chromium: browser.version(),
    settings: { locale, state, sizes, timezone: 'UTC', scale: 1 }, results: [], unexpected: [],
  };
  try {
    for (const size of Object.keys(sizes)) {
      try {
        await scenario(browser, { ...values, config, fixture }, report, size);
      } catch (error) {
        report.unexpected.push({ viewport: size, error: error.message.split('\n')[0] });
        throw error;
      }
    }
    const known = [...new Set(report.results.flatMap(row => row.differences))];
    console.log(side, state, locale, report.results.length, 'captures', known);
    if (values.strict && known.length) process.exitCode = 1;
  } finally {
    writeFileSync(join(output, 'capture.json'), JSON.stringify(report, null, 2) + '\n');
    await browser.close();
  }
}

if (require.main === module) main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
