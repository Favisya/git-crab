'use strict';

// Check project policy even if the separate Pages API is unavailable.
const assert = require('node:assert/strict');
const { readFileSync, writeFileSync } = require('node:fs');
const { E7_BASE: base, E7_ROOT: root, E7_LABEL: label } = process.env;
const credentials = JSON.parse(readFileSync(process.env.E7_CREDS));
const id = readFileSync(root + '/git/id', 'utf8').trim();
const project = '/api/v4/projects/' + id;
const pages = project + '/pages';
const round = process.env.E8_REPLAY === '1' ? 'B' : 'A';
const name = process.argv[2];
const statuses = [];

async function request(role, path, status, input) {
    const method = !input ? 'GET' : path === project ? 'PUT' : 'PATCH';
    const reply = await fetch(base + path, {
        method, redirect: 'manual', signal: AbortSignal.timeout(30000),
        headers: { 'PRIVATE-TOKEN': credentials[role].token, 'Content-Type': 'application/json' },
        body: JSON.stringify(input),
    });
    statuses.push(reply.status);
    assert.equal(reply.status, status);
    if (status === 200) return reply.json();
    assert.equal(reply.headers.get('location'), null);
    const denial = await reply.json();
    assert.deepEqual(Object.keys(denial), ['message']);
    assert.match(denial.message, status === 403
        ? /^(403 )?(forbidden|insufficient permissions)$/i
        : /^(404 )?(project )?not found$/i);
}

function policy(repo) {
    assert.equal(repo.id, Number(id));
    assert.equal(repo.path_with_namespace, credentials.owner.username + '/' + label + '-git');
    assert.equal(repo.visibility, 'private');
    return repo.pages_access_level;
}

// Only change a previously assigned unique address on the unpublished fixture.
// A first enable would allocate a new domain that cannot be rolled back by PATCH.
function settings(data, unique) {
    assert.deepEqual(data.deployments, []);
    assert.equal(data.pages_primary_domain, null);
    assert.equal(data.force_https, false);
    assert.equal(data.is_unique_domain_enabled, unique);
    const url = new URL(data.url);
    assert.ok(['http:', 'https:'].includes(url.protocol));
    assert.equal(url.username + url.password + url.search + url.hash, '');
    const parts = [url.hostname.split('.')[0], ...url.pathname.split('/').filter(Boolean)];
    const slug = label + '-git';
    if (unique) {
        const assigned = new RegExp('^' + slug + '-(?:[0-9a-f]{6}|[0-9a-f]{12})$');
        assert.ok(parts.some(part => assigned.test(part)));
    } else {
        assert.equal(parts.at(-1), slug);
        assert.equal(parts.at(-2), credentials.owner.username);
    }
    return data;
}

async function run() {
    assert.match(base, /^https:\/\/127\.0\.0\.1:1844[67]$/);
    assert.match(label, /^e7[a-f0-9]{8}$/);
    assert.match(id, /^[1-9]\d*$/);
    const initial = policy(await request('owner', project, 200));
    assert.equal(initial, 'private');
    const service = name === 'pages_settings';
    const path = service ? pages : project;
    const change = service ? { pages_unique_domain_enabled: false } : { pages_access_level: 'disabled' };
    const restore = service ? { pages_unique_domain_enabled: true } : { pages_access_level: initial };
    const state = (row, changed) => service ? settings(row, !changed) : policy(row);
    const read = async changed => state(await request('owner', path, 200), changed);
    const before = service ? await read(false) : initial;
    let changed;
    try {
        for (const [role, denial] of [['outsider', 404], ['reporter', 403], ['developer', 403]]) {
            if (service || role === 'outsider') await request(role, path, denial);
            else assert.equal(policy(await request(role, path, 200)), initial);
            await request(role, path, denial, change);
            assert.deepEqual(await read(false), before);
        }
        const saved = state(await request('owner', path, 200, change), true);
        changed = await read(true);
        assert.deepEqual(changed, saved);
        if (service) assert.notEqual(changed.url, before.url);
        else {
            assert.equal(changed, 'disabled');
            assert.equal(policy(await request('reporter', project, 200)), changed);
        }
    } finally {
        // Even a failed or denied write may have committed before the response.
        const restored = await request('owner', path, 200, restore);
        assert.deepEqual(await read(false), before);
        assert.deepEqual(state(restored, false), before);
    }
    assert.equal(policy(await request('owner', project, 200)), initial);
    return service
        ? { round, deniedUnchanged: true, unique: [before.is_unique_domain_enabled, changed.is_unique_domain_enabled, true], urlRestored: true, deployments: 0 }
        : { round, deniedUnchanged: true, levels: [initial, changed, initial] };
}

run().then(observed => {
    writeFileSync(root + '/detail.json', JSON.stringify({ observed }));
}).catch(error => {
    if (name === 'pages_settings' && statuses.length === 2 && statuses[1] === 404) {
        writeFileSync(root + '/detail.json', JSON.stringify({ unavailable: 'owner_get_404' }));
    }
    console.error('E8', name, error.name, statuses);
    process.exitCode = 1;
}).finally(() => writeFileSync(root + '/statuses', statuses.join('\n') + '\n'));
