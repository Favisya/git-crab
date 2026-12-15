'use strict';

// Exercise the real consent form and receive the one-use code on a loopback TLS listener.
const assert = require('node:assert/strict');
const { chromium, request } = require('playwright');
const { readFileSync } = require('node:fs');
const { createHash, randomBytes, X509Certificate } = require('node:crypto');
const https = require('node:https');
const read = file => JSON.parse(readFileSync(file, 'utf8'));
const base = 'https://127.0.0.1:18446';
const callback = 'https://127.0.0.1:18460/callback';
const actor = read(process.env.E7_CE_CREDS);
const app = read(process.argv[2]);
assert.equal(app.callback_url, callback);
const cert = readFileSync(process.env.E7_CA);
const spki = new X509Certificate(cert).publicKey.export({ format: 'der', type: 'spki' });
const pin = createHash('sha256').update(spki).digest('base64');
const state = randomBytes(24).toString('hex');
let code;
const receiver = https.createServer({ cert, key: readFileSync(process.env.E7_KEY) }, (req, res) => {
  const url = new URL(req.url, callback);
  if (req.method !== 'GET' || url.pathname !== '/callback' ||
      url.searchParams.get('state') !== state || !url.searchParams.get('code') || code) {
    return res.writeHead(400).end();
  }
  code = url.searchParams.get('code');
  res.end('Received');
});

async function main() {
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM,
    args: ['--ignore-certificate-errors-spki-list=' + pin],
  });
  try {
    await new Promise((ok, fail) => receiver.once('error', fail).listen(18460, '127.0.0.1', ok));
    const page = await browser.newPage({ locale: 'en-US', serviceWorkers: 'block' });
    await page.route('**/*', route => {
      const url = route.request().url();
      return url.startsWith(base + '/') || url.startsWith(callback + '?') ? route.continue() : route.abort();
    });
    await page.goto(base + '/users/sign_in');
    await page.locator('[name="user[login]"]').fill(actor.username);
    const password = page.locator('[name="user[password]"]');
    await password.fill(actor.password);
    await password.press('Enter');
    await page.waitForURL(u => u.pathname !== '/users/sign_in', { waitUntil: 'domcontentloaded' });
    const query = new URLSearchParams({
      response_type: 'code', client_id: app.application_id, redirect_uri: callback, scope: 'read_user', state,
    });
    await page.goto(base + '/oauth/authorize?' + query);
    if (!code) await page.locator('[data-testid=authorization-button], button[name=decision][value=authorize]').press('Enter');
    await page.waitForURL(u => u.origin + u.pathname === callback);
    assert.ok(code);
    const form = {
      client_id: app.application_id, client_secret: app.secret, grant_type: 'authorization_code',
      redirect_uri: callback, code,
    };
    const api = await request.newContext();
    const token = await api.post(base + '/oauth/token', { form, maxRedirects: 0 });
    assert.equal(token.status(), 200);
    const bearer = (await token.json()).access_token;
    assert.ok(bearer);
    const identity = await api.get(base + '/api/v4/user', {
      headers: { Authorization: 'Bearer ' + bearer }, maxRedirects: 0,
    });
    assert.equal(identity.status(), 200);
    assert.equal((await identity.json()).username, actor.username);
    const second = await api.post(base + '/oauth/token', { form, maxRedirects: 0 });
    assert.ok([400, 401].includes(second.status()));
    await api.dispose();
    console.log(JSON.stringify({ callback, state: true, owner: actor.username, replay: second.status() }));
  } finally {
    receiver.close();
    await browser.close();
  }
}

main().catch(error => {
  // Browser errors can include the authorization code in a URL.
  console.error('OAuth check failed', error.name, error.stack.split('\n').filter(l => l.includes('callback.cjs:')).join('\n'));
  process.exitCode = 1;
});
