'use strict';

// Run after creating this round's release and staging environment.
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const { readFileSync, writeFileSync } = require('node:fs');

const { E7_BASE: base, E7_ROOT: root, E7_LABEL: label } = process.env;
const credentials = JSON.parse(readFileSync(process.env.E7_CREDS));
const project = readFileSync(root + '/git/id', 'utf8').trim();
const api = '/api/v4/projects/' + project;
const round = process.env.E8_REPLAY === '1' ? 'B' : 'A';
const tag = round === 'A' ? 'v1' : 'v2';
const release = '/releases/' + tag;
const links = release + '/assets/links';
const raw = '/repository/files/file-00.bin/raw?ref=main';
const kind = process.argv[2];
const statuses = [];

async function request(role, method, path, status, input) {
    const headers = { 'PRIVATE-TOKEN': credentials[role].token };
    if (input !== undefined) headers['Content-Type'] = 'application/json';
    const response = await fetch(base + api + path, {
        method, headers, signal: AbortSignal.timeout(30000), redirect: 'manual', body: JSON.stringify(input),
    });
    statuses.push(response.status);
    assert.equal(response.status, status);
    if (status === 302) {
        const target = response.headers.get('location');
        assert.ok(target);
        await response.body?.cancel();
        return new URL(target, base + api + path).href;
    }
    if (status >= 400) {
        assert.equal(response.headers.get('location'), null);
        const message = await response.text();
        assert.doesNotMatch(message, /file-00\.bin|E8 links|E8 notes|E8 environment/);
    } else if (status !== 204) {
        return path === raw ? Buffer.from(await response.arrayBuffer()) : response.json();
    }
}

const get = (path, role = 'owner') => request(role, 'GET', path, 200);

function idOf(value) {
    assert.ok(Number.isSafeInteger(value.id) && value.id > 0);
    return value.id;
}

async function denied(method, path, before, input) {
    for (const [role, status] of [['outsider', 404], ['reporter', 403]]) {
        await request(role, method, path, status, input);
        assert.deepEqual(await get(path), before);
    }
}

async function notes() {
    const original = await get(release);
    const head = execFileSync('git', ['-C', root + '/git/repo', 'rev-parse', 'main'], { encoding: 'utf8' }).trim();
    assert.match(head, /^[a-f0-9]{40}$/);
    assert.equal(original.commit.id, head);
    assert.equal(original.tag_name, tag);
    assert.equal(original.author.username, credentials.owner.username);
    assert.equal(original.description, 'First');
    const edit = { description: 'E8 notes ' + round };
    await denied('PUT', release, original, edit);
    const descriptions = [];
    for (const [role, description] of [['developer', edit.description], ['owner', original.description]]) {
        const saved = await request(role, 'PUT', release, 200, { description });
        const shown = await get(release, 'reporter');
        for (const result of [saved, shown]) {
            assert.equal(result.description, description);
            assert.equal(result.commit.id, head);
            assert.equal(result.author.username, original.author.username);
            assert.equal(result.tag_name, tag);
            assert.equal(result.released_at, original.released_at);
            assert.deepEqual(result.assets.links, []);
        }
        descriptions.push(shown.description);
    }
    return { tag, descriptions, deniedUnchanged: true };
}

async function assets() {
    const original = { name: 'E8 links ' + round, url: base + api + raw, link_type: 'other' };
    const changes = { name: original.name + ' edited', url: original.url.replace('ref=main', 'ref=' + tag), link_type: 'package' };
    assert.deepEqual(await get(links), []);
    await denied('POST', links, [], original);
    const created = await request('developer', 'POST', links, 201, original);
    const id = idOf(created);
    const item = links + '/' + id;
    async function verify(link, fields) {
        for (const key of Object.keys(fields)) assert.equal(link[key], fields[key]);
        assert.equal(link.id, id);
        assert.equal(link.direct_asset_url, fields.url);
        assert.deepEqual(await get(item, 'reporter'), link);
        assert.deepEqual(await get(links), [link]);
    }
    await verify(created, original);
    await request('outsider', 'GET', item, 404);
    await request('developer', 'POST', links, 400, original);
    await verify(created, original);
    await denied('PUT', item, created, changes);
    const edited = await request('owner', 'PUT', item, 200, changes);
    await verify(edited, changes);
    await denied('DELETE', item, edited);
    assert.deepEqual(await request('developer', 'DELETE', item, 200), edited);
    await request('owner', 'GET', item, 404);
    assert.deepEqual(await get(links), []);
    return { tag, types: [created.link_type, edited.link_type], deniedUnchanged: true, deleted: true };
}

async function download(repo) {
    const suffix = '/bin/check-' + round + '.bin';
    const file = '/downloads' + suffix;
    const target = base + api + raw;
    const link = await request('developer', 'POST', links, 201, {
        name: 'E8 links download ' + round, url: target, link_type: 'package', direct_asset_path: suffix,
    });
    const item = links + '/' + idOf(link);
    const latest = '/releases/permalink/latest' + file;
    const tagged = release + file;
    const directUrlMatches = link.direct_asset_url === repo.web_url + '/-' + tagged;
    // Only issue requests to the known paths. Never forward the token to a returned URL.
    await request('outsider', 'GET', latest, 404);
    await request('outsider', 'GET', tagged, 404);
    assert.equal(await request('reporter', 'GET', latest, 302), base + api + tagged);
    assert.equal(await request('reporter', 'GET', tagged, 302), target);
    const bytes = await get(raw, 'reporter');
    assert.deepEqual(bytes, execFileSync('git', ['-C', root + '/git/repo', 'show', 'main:file-00.bin']));
    assert.deepEqual(await request('owner', 'DELETE', item, 200), link);
    await request('owner', 'GET', tagged, 404);
    assert.deepEqual(await get(links), []);
    return { tag, directUrlMatches, deleted: true, fileSha256: createHash('sha256').update(bytes).digest('hex') };
}

async function environment() {
    const list = '/environments';
    // Project activity changes independently. Compare every environment field and its project ID.
    const state = row => ({ ...row, project: idOf(row.project) });
    const before = (await get(list)).map(state);
    const name = 'e8-check-' + round.toLowerCase();
    const fields = { name, description: 'E8 environment', tier: 'testing', auto_stop_setting: 'always' };
    assert.equal(before.some(row => row.name === name), false);
    const created = await request('developer', 'POST', list, 201, fields);
    const item = list + '/' + idOf(created);
    const stop = item + '/stop?force=true';
    const original = await get(item);
    for (const [key, expected] of Object.entries(fields)) assert.equal(original[key], expected);
    assert.equal(original.id, created.id);
    assert.equal(original.state, 'available');
    const update = { description: 'E8 environment edited', tier: 'development', auto_stop_setting: 'with_action' };
    await request('outsider', 'GET', item, 404);
    await denied('PUT', item, original, update);
    const saved = await request('developer', 'PUT', item, 200, update);
    const changed = await get(item);
    for (const row of [saved, changed]) {
        for (const [key, expected] of Object.entries(update)) assert.equal(row[key], expected);
        assert.equal(row.name, name);
        assert.equal(row.id, original.id);
        assert.equal(row.state, 'available');
    }
    await request('developer', 'DELETE', item, 403);
    assert.deepEqual(await get(item), changed);
    await request('outsider', 'POST', stop, 404);
    assert.deepEqual(await get(item), changed);
    await request('reporter', 'POST', stop, 403);
    assert.deepEqual(await get(item), changed);
    await request('developer', 'POST', item + '/stop', 400);
    assert.deepEqual(await get(item), changed);
    const stopped = state(await request('developer', 'POST', stop, 200));
    assert.equal(stopped.state, 'stopped');
    assert.equal(stopped.id, original.id);
    assert.equal(stopped.auto_stop_at, null);
    assert.ok(stopped.updated_at);
    assert.deepEqual(state(await request('developer', 'POST', stop, 200)), stopped);
    const final = await get(item);
    assert.equal(final.state, 'stopped');
    assert.equal(final.updated_at, stopped.updated_at);
    await denied('DELETE', item, final);
    await request('developer', 'DELETE', item, 204);
    await request('owner', 'GET', item, 404);
    await request('developer', 'DELETE', item, 404);
    assert.deepEqual((await get(list)).map(state), before);
    return { name, states: [original.state, final.state], deniedUnchanged: true, stopRetryUnchanged: true, deleted: true };
}

async function run() {
    assert.match(base, /^https:\/\/127\.0\.0\.1:1844[67]$/);
    assert.match(label, /^e7[a-f0-9]{8}$/);
    assert.match(project, /^[1-9]\d*$/);
    const repo = await get('');
    assert.equal(repo.id, Number(project));
    assert.equal(repo.visibility, 'private');
    assert.equal(repo.path_with_namespace, credentials.owner.username + '/' + label + '-git');
    const scenarios = { release_notes: notes, release_links: assets, release_download: download, environment_lifecycle: environment };
    const observed = await scenarios[kind](repo);
    writeFileSync(root + '/detail.json', JSON.stringify({ observed }));
    if (kind === 'release_download') assert.equal(observed.directUrlMatches, true);
}

run().catch(error => {
    console.error('E8', kind, error.name, statuses);
    process.exitCode = 1;
}).finally(() => writeFileSync(root + '/statuses', statuses.join('\n') + '\n'));
