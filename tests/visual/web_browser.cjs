'use strict';

const assert = require('node:assert/strict');
const sizes = { desktop: { width: 1440, height: 900 }, mobile: { width: 390, height: 844 } };

async function openContext(browser, config, locale, size) {
  const { origin } = new URL(config.base);
  const ctx = await browser.newContext({
    baseURL: origin, viewport: sizes[size], screen: sizes[size], locale, timezoneId: 'UTC',
    reducedMotion: 'reduce', colorScheme: 'light', deviceScaleFactor: 1,
    isMobile: size === 'mobile', hasTouch: size === 'mobile', serviceWorkers: 'block',
  });
  const errors = new Set();
  ctx.assertClean = () => assert.deepEqual([...errors], [], 'Failed assets or external requests');
  const sameOrigin = url => {
    const target = new URL(url).origin.replace(/^ws/, 'http');
    if (target !== origin) errors.add('external ' + target);
    return target === origin;
  };
  ctx.on('request', request => sameOrigin(request.url()));
  await ctx.route('**/*', route => sameOrigin(route.request().url()) ? route.continue() : route.abort());
  await ctx.routeWebSocket('**/*', ws => { if (sameOrigin(ws.url())) ws.connectToServer(); });
  function checkAsset(request, error) {
    if (['script', 'stylesheet', 'font', 'image'].includes(request.resourceType()))
      errors.add(error + ' ' + new URL(request.url()).pathname);
  }
  ctx.on('response', response => {
    if (response.status() >= 400) checkAsset(response.request(), response.status());
  });
  ctx.on('requestfailed', request => {
    const reason = request.failure()?.errorText;
    if (reason !== 'net::ERR_ABORTED') checkAsset(request, reason);
  });
  return ctx;
}

async function signIn(page, config) {
  await page.goto(config.base + '/users/sign_in');
  await page.locator('[name="user[login]"]').fill(config.username);
  await page.locator('[name="user[password]"]').fill(config.password);
  await page.getByTestId('sign-in-button').click();
  await page.waitForURL(url => url.pathname !== '/users/sign_in');
  const response = await page.request.get(config.base + '/api/v4/user', { maxRedirects: 0 });
  assert.equal(response.status(), 200);
  assert.equal((await response.json()).username, config.username);
}

module.exports = { openContext, signIn, sizes };
