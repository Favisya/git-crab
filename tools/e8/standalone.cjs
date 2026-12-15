'use strict';

// Reuse the standalone cutover checks on the E8 projects, including the inherited B state.
const assert = require('node:assert/strict');
const { readFileSync, writeFileSync } = require('node:fs');
const { checkProfile } = require('../../tests/visual/ce_assets.cjs');
const { base, credentials, launch, login, logout } = require('./browser.cjs');

const { E7_ROOT: root, E7_LABEL: label } = process.env;
const statuses = [];

async function get(path, expected, headers) {
    const response = await fetch(base + path, { headers, redirect: 'manual', signal: AbortSignal.timeout(30000) });
    statuses.push(response.status);
    assert.equal(response.status, expected, path);
    if (expected !== 200) await response.body?.cancel();
    return response;
}

async function profile() {
    const redirect = await get('/-/user_settings/profile', 302, { Accept: 'text/html' });
    const target = new URL(redirect.headers.get('location'), base);
    assert.equal(target.origin, base);
    assert.equal(target.pathname, '/users/sign_in');
    await get('/api/v4/user', 401);

    const browser = await launch();
    try {
        const page = await login(browser, credentials.owner);
        try {
            return await checkProfile(page, status => statuses.push(status));
        } finally {
            await logout(page);
        }
    } finally {
        await browser.close();
    }
}

async function access() {
    const id = readFileSync(root + '/registry/project', 'utf8').trim();
    assert.match(id, /^\d+$/);
    const project = '/api/v4/projects/' + id;
    const path = credentials.owner.username + '/' + label + '-registry';
    const response = await get(project, 200, { 'PRIVATE-TOKEN': credentials.owner.token });
    const metadata = await response.json();
    assert.equal(metadata.path_with_namespace, path);
    assert.equal(metadata.visibility, 'private');
    await get(project, 404);
    // registry.sh verifies the latest published manifest as Reporter in each phase.
    const tag = readFileSync(root + '/registry/last', 'utf8').trim();
    assert.match(tag, /^\d+\.0\.[1-9]\d*$/);
    const denied = await get('/v2/' + path + '/manifests/' + tag, 401,
        { Accept: 'application/vnd.oci.image.manifest.v1+json' });
    const challenge = denied.headers.get('www-authenticate');
    assert.match(challenge, /^Bearer /i);
    assert.ok(challenge.includes('realm="' + base + '/jwt/auth"'));
    assert.ok(challenge.includes('service="container_registry"'));
    return { privateProjectHidden: true, manifestTag: tag, manifestRequiresAuth: true };
}

async function run() {
    assert.match(label, /^e7[a-f0-9]{8}$/);
    const scenario = process.argv[2];
    assert.ok(['standalone_profile', 'standalone_access'].includes(scenario));
    try {
        const detail = scenario === 'standalone_profile' ? await profile() : await access();
        writeFileSync(root + '/detail.json', JSON.stringify(detail));
    } finally {
        writeFileSync(root + '/statuses', statuses.join('\n') + '\n');
    }
}

run().catch(error => {
    console.error('E8', process.argv[2], error.name, statuses);
    process.exitCode = 1;
});
