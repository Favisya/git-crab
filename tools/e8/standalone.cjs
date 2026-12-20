'use strict';

// Reuse the standalone cutover checks on the E8 projects, including the inherited B state.
const assert = require('node:assert/strict');
const { readFileSync, writeFileSync } = require('node:fs');
const { checkProfile, checkReadme } = require('../../tests/visual/ce_assets.cjs');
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

async function asOwner(check) {
    const browser = await launch();
    try {
        const page = await login(browser, credentials.owner);
        try {
            return await check(page);
        } finally {
            await logout(page);
        }
    } finally {
        await browser.close();
    }
}

async function profile() {
    const redirect = await get('/-/user_settings/profile', 302, { Accept: 'text/html' });
    const target = new URL(redirect.headers.get('location'), base);
    assert.equal(target.origin, base);
    assert.equal(target.pathname, '/users/sign_in');
    await get('/api/v4/user', 401);

    return asOwner(page => checkProfile(page, status => statuses.push(status)));
}

async function dismissTreeHint() {
    // Use CE's dismiss_user_callout mutation before opening the file tree.
    // Otherwise a client-side timer can dismiss the hint during navigation.
    const response = await fetch(base + '/api/graphql', {
        method: 'POST', redirect: 'manual', signal: AbortSignal.timeout(30000),
        headers: { 'Content-Type': 'application/json', 'PRIVATE-TOKEN': credentials.owner.token },
        body: JSON.stringify({
            operationName: 'dismissUserCallout',
            query: `mutation dismissUserCallout($input: UserCalloutCreateInput!) {
                userCalloutCreate(input: $input) { errors userCallout { dismissedAt featureName } }
            }`,
            variables: { input: { featureName: 'file_tree_browser_popover' } },
        }),
    });
    statuses.push(response.status);
    assert.equal(response.status, 200);
    const reply = await response.json();
    assert.ok(!reply.errors?.length);
    const { errors, userCallout } = reply.data.userCalloutCreate;
    assert.deepEqual(errors, []);
    assert.equal(userCallout.featureName, 'FILE_TREE_BROWSER_POPOVER');
    assert.ok(Number.isFinite(Date.parse(userCallout.dismissedAt)));
    return userCallout.dismissedAt;
}

async function readme() {
    const id = readFileSync(root + '/ci/project', 'utf8').trim();
    assert.match(id, /^\d+$/);
    const file = '/api/v4/projects/' + id + '/repository/files/README.md/raw?ref=main';
    await get(file, 404, { 'PRIVATE-TOKEN': credentials.outsider.token });
    const raw = await get(file, 200, { 'PRIVATE-TOKEN': credentials.owner.token });
    assert.equal(await raw.text(), '# Interface parity\n');
    const dismissedAt = await dismissTreeHint();
    assert.equal(await dismissTreeHint(), dismissedAt);
    const viewer = await asOwner(page => checkReadme(page, '/' + credentials.owner.username + '/' + label + '-ci'));
    return { ...viewer, treeHintRetryUnchanged: true };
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
    const checks = { standalone_profile: profile, standalone_access: access, standalone_readme: readme };
    assert.ok(Object.hasOwn(checks, scenario));
    try {
        const detail = await checks[scenario]();
        writeFileSync(root + '/detail.json', JSON.stringify(detail));
    } finally {
        writeFileSync(root + '/statuses', statuses.join('\n') + '\n');
    }
}

run().catch(error => {
    console.error('E8', process.argv[2], error.name, statuses);
    process.exitCode = 1;
});
