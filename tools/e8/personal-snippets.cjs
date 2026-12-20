'use strict';

// Both clients write private files. Read the bytes independently through REST
// after each mutation, including rejected requests from an unrelated account.
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { readFileSync, writeFileSync } = require('node:fs');
const { E7_BASE: base, E7_ROOT: root, E7_LABEL: label, CE_CHECKOUT: checkout } = process.env;
const { owner, outsider } = JSON.parse(readFileSync(process.env.E7_CREDS));
const pin = '1d622aeef067af01274e9569ac3760c8c15c7e1d';
const round = process.env.E8_REPLAY === '1' ? 'B' : 'A';
const statuses = [];
const api = '/api/v4/snippets';
const file = 'sample.py';
const prefix = 'E8 private snippet ' + round;

async function request(actor, method, path, status, body) {
    const headers = { 'Content-Type': 'application/json' };
    if (actor) headers['PRIVATE-TOKEN'] = actor.token;
    const response = await fetch(base + path, {
        method, headers, body: JSON.stringify(body), redirect: 'manual', signal: AbortSignal.timeout(30000),
    });
    statuses.push(response.status);
    assert.equal(response.status, status);
    const text = await response.text();
    if (status === 404) {
        assert.ok(!text.includes(prefix) && !text.includes(file));
    } else if (status === 204) {
        assert.equal(text, '');
    } else {
        return path.endsWith('/raw') ? text : JSON.parse(text);
    }
}

async function graphql(actor, source, variables) {
    const query = execFileSync('git', ['-C', checkout, 'show', pin + ':' + source], { encoding: 'utf8' });
    return request(actor, 'POST', '/api/graphql', 200, { query, variables });
}

async function mutate(actor, action, variables) {
    const field = action === 'delete' ? 'destroySnippet' : action + 'Snippet';
    const source = 'app/assets/javascripts/snippets/mutations/' + action + '_snippet.mutation.graphql';
    const result = await graphql(actor, source, variables);
    if (actor === outsider) {
        assert.deepEqual(result.data, { [field]: null });
        assert.deepEqual(result.errors.map(e => [e.path, e.message]), [[[field],
            "The resource that you are attempting to access does not exist or you don't have permission to perform this action",
        ]]);
        return;
    }
    assert.equal(result.errors, undefined);
    assert.deepEqual(result.data[field].errors, []);
    if (action === 'delete') return;
    const { id, webUrl } = result.data[field].snippet;
    assert.match(id, /^gid:\/\/gitlab\/PersonalSnippet\/[1-9]\d*$/);
    const number = Number(id.split('/').pop());
    assert.equal(new URL(webUrl, base).pathname, '/-/snippets/' + number);
    return number;
}

async function exercise(client) {
    const title = prefix + ' ' + client;
    const content = value => 'print("' + value + '")';
    const input = (action, title) => ({
        title, visibilityLevel: 'private',
        blobActions: [{ action, filePath: file, previousPath: file, content: content(title) }],
    });
    const rest = client === 'REST';
    const id = rest
        ? (await request(owner, 'POST', api, 201, {
            title, visibility: 'private', files: [{ file_path: file, content: content(title) }],
        })).id
        : await mutate(owner, 'create', { input: input('create', title) });
    assert.ok(Number.isSafeInteger(id) && id > 0);
    const path = api + '/' + id;
    const gid = 'gid://gitlab/PersonalSnippet/' + id;
    async function read(expected) {
        const row = await request(owner, 'GET', path, 200);
        assert.equal(row.id, id);
        assert.equal(row.title, expected);
        assert.equal(row.visibility, 'private');
        assert.equal(row.author.username, owner.username);
        assert.equal(row.project_id, null);
        assert.deepEqual(row.files.map(f => f.path), [file]);
        assert.equal(await request(owner, 'GET', path + '/raw', 200), content(expected));
    }
    async function update(actor, replacement) {
        if (rest) {
            await request(actor, 'PUT', path, actor === owner ? 200 : 404, {
                title: replacement,
                files: [{ action: 'update', file_path: file, content: content(replacement) }],
            });
        } else {
            const updated = await mutate(actor, 'update', { input: { id: gid, ...input('update', replacement) } });
            if (actor === owner) assert.equal(updated, id);
        }
    }
    const remove = actor => rest
        ? request(actor, 'DELETE', path, actor === owner ? 204 : 404)
        : mutate(actor, 'delete', { id: gid });
    await read(title);
    await request(outsider, 'GET', path, 404);
    await request(outsider, 'GET', path + '/raw', 404);
    await update(outsider, title + ' denied');
    await remove(outsider);
    await read(title);
    await update(owner, title + ' updated');
    await read(title + ' updated');
    await remove(owner);
    await request(owner, 'GET', path, 404);
    await request(owner, 'GET', path + '/raw', 404);
    return id;
}

async function run() {
    assert.match(base, /^https:\/\/127\.0\.0\.1:1844[67]$/);
    assert.match(label, /^e7[a-f0-9]{8}$/);
    assert.match(owner.username, /^e8[a-f0-9]{12}owner$/);
    assert.notEqual(owner.token, outsider.token);
    const query = 'app/graphql/queries/snippet/user_permissions.query.graphql';
    const reply = await graphql(owner, query);
    assert.equal(reply.errors, undefined);
    const user = reply.data.currentUser;
    assert.equal(user.__typename, 'CurrentUser');
    assert.equal(user.id, 'gid://gitlab/User/' + owner.id);
    assert.deepEqual(user.userPermissions, { __typename: 'UserPermissions', createSnippet: true });
    assert.deepEqual(await graphql(null, query), { data: { currentUser: null } });
    const rest = await exercise('REST');
    const apollo = await exercise('GraphQL');
    assert.ok(apollo > rest);
    const observed = { round, clients: ['REST', 'GraphQL'], privateBytesUnchanged: true, deleted: 2 };
    writeFileSync(root + '/detail.json', JSON.stringify({ observed }));
}

run().catch(error => {
    console.error('E8 personal_snippets', error.name, statuses);
    process.exitCode = 1;
}).finally(() => writeFileSync(root + '/statuses', statuses.join('\n') + '\n'));
