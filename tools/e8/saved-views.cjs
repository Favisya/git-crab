'use strict';

// Run on the disposable issue. Read the private view through both CE clients.
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { operationLoader } = require('../../tests/compat/graphql_catalog.cjs');
const denied = "The resource that you are attempting to access does not exist or you don't have permission to perform this action";

function documents(checkout) {
    const gql = require(process.env.E8_GRAPHQL_MODULE || join(checkout, 'node_modules/graphql'));
    assert.equal(gql.version, '16.11.0');
    const load = operationLoader(gql, checkout);
    const items = 'app/assets/javascripts/work_items/';
    const list = items + 'list/graphql/';
    const paths = {
        savedViews: list + 'work_item_saved_views_namespace.query',
        workItemSavedViewCreate: list + 'create_saved_view.mutation',
        namespaceSavedView: list + 'namespace_saved_view.query',
        workItemSavedViewUpdate: list + 'update_saved_view.mutation',
        getNamespaceSavedView: 'app/graphql/queries/mcp/work_items/get_saved_view.query',
        workItemSavedViewUnsubscribe: list + 'unsubscribe_from_saved_view.mutation',
        subscribeToSavedView: items + 'graphql/subscribe_to_saved_view.mutation',
        workItemSavedViewDelete: items + 'graphql/delete_saved_view.mutation',
    };
    const queries = {};
    for (const [name, path] of Object.entries(paths)) {
        const kind = path.endsWith('.query') ? 'query' : 'mutation';
        queries[name] = load({ name, source: path + '.graphql', kind }).query;
    }
    assert.equal(createHash('sha256').update(JSON.stringify(queries)).digest('hex'),
        'f7f0e523442872fc5bf14ae82c964d728958e4de8eba34f430dd37cc05b25d61');
    return queries;
}

module.exports = async function savedViews({ checkout, owner, outsider, fullPath, issue, request, round }) {
    const queries = documents(checkout);
    const send = (actor, operationName, variables) => request(actor, 'POST', '/api/graphql', 200,
        { operationName, query: queries[operationName], variables });
    const initial = {
        name: 'Check ' + round, description: issue.title, filters: { iid: String(issue.iid), state: 'opened' },
        displaySettings: { viewMode: 'list' }, sort: 'TITLE_ASC', isPrivate: true,
    };
    const author = { id: 'gid://gitlab/User/' + owner.id, name: owner.username, username: owner.username,
        avatarUrl: null, webPath: '/' + owner.username, webUrl: new URL('/' + owner.username, issue.web_url).href };
    const userPermissions = { updateSavedView: true, deleteSavedView: true, updateSavedViewVisibility: true };
    const list = () => send(owner, 'savedViews', { fullPath });
    const empty = await list();
    const ns = empty.data.namespace.id;
    assert.match(ns, /^gid:\/\/gitlab\/Namespaces::ProjectNamespace\/[1-9]\d*$/);
    assert.deepEqual(empty, { data: { namespace: { id: ns, savedViews: { nodes: [], pageInfo: {
        hasNextPage: false, hasPreviousPage: false, startCursor: null, endCursor: null,
    } } } } });
    const denials = [];
    async function mutate(actor, action, input) {
        const field = 'workItemSavedView' + action;
        const op = action === 'Subscribe' ? 'subscribeToSavedView' : field;
        const reply = await send(actor, op, { input });
        if (actor === outsider) {
            assert.deepEqual(reply, { data: { [field]: null },
                errors: [{ message: denied, locations: [{ line: 2, column: 3 }], path: [field] }] });
            denials.push(field);
            return;
        }
        const savedView = reply.data[field].savedView;
        const expected = action === 'Unsubscribe' ? { savedView } : { savedView, errors: [] };
        assert.deepEqual(reply, { data: { [field]: expected } });
        return savedView;
    }
    const create = { namespacePath: fullPath, ...initial };
    await mutate(outsider, 'Create', create);
    assert.deepEqual(await list(), empty);
    const viewId = /^gid:\/\/gitlab\/WorkItems::SavedViews::SavedView\/[1-9]\d*$/;
    const subscriptions = [];
    async function read(view) {
        const reply = await send(owner, 'namespaceSavedView', { fullPath, id: view.id });
        const current = view.subscribed ? [{ id: view.id }] : [];
        assert.deepEqual(reply, { data: { namespace: { id: ns, subscribedSavedViewLimit: 5,
            currentSavedViews: { nodes: current }, savedViews: { nodes: [view] } } } });
        return reply.data.namespace.savedViews.nodes[0].subscribed;
    }
    let key;
    try {
        const created = await mutate(owner, 'Create', create);
        const { id } = created;
        assert.match(id, viewId);
        const vars = { fullPath, id };
        assert.ok(Number.isFinite(Date.parse(created.updatedAt)));
        assert.deepEqual(created, { ...initial, id, author, lastUpdatedBy: author, userPermissions,
            subscribed: true, updatedAt: created.updatedAt });
        subscriptions.push(await read(created));
        key = { id };
        if (round === 'B') {
            const { E7_SIDE: side, E8_OUTPUT, FBASE } = process.env;
            assert.ok(side === 'ce' || side === 'forge');
            const file = join(side === 'ce' ? FBASE : E8_OUTPUT, 'saved-view-sequence');
            const previous = readFileSync(file, 'utf8').trim();
            assert.match(previous, /^[1-9]\d*$/);
            assert.ok(BigInt(id.split('/').at(-1)) > BigInt(previous));
        }
        for (const name of ['namespaceSavedView', 'getNamespaceSavedView']) {
            assert.deepEqual(await send(outsider, name, vars), { data: { namespace: null } });
        }
        await mutate(outsider, 'Update', { id, name: 'Denied' });
        await mutate(outsider, 'Unsubscribe', { id });
        await read(created);
        const changes = { name: 'Edited ' + round, sort: 'TITLE_DESC', displaySettings: { viewMode: 'table' } };
        const edited = await mutate(owner, 'Update', { id, ...changes });
        assert.ok(Date.parse(edited.updatedAt) >= Date.parse(created.updatedAt));
        assert.deepEqual(edited, { ...created, ...changes, updatedAt: edited.updatedAt });
        const row = { id, ...changes, filters: initial.filters, description: initial.description };
        assert.deepEqual(await send(owner, 'getNamespaceSavedView', vars),
            { data: { namespace: { id: ns, savedViews: { nodes: [row] } } } });
        assert.deepEqual(await mutate(owner, 'Unsubscribe', { id }), { id });
        await mutate(outsider, 'Subscribe', { id });
        subscriptions.push(await read({ ...edited, subscribed: false }));
        assert.deepEqual(await mutate(owner, 'Subscribe', { id }), { id });
        await mutate(outsider, 'Delete', { id });
        subscriptions.push(await read(edited));
    } finally {
        // A lost create response can still leave a committed view in this empty namespace.
        if (!key) {
            const rows = (await list()).data.namespace.savedViews.nodes;
            if (rows.length === 1 && rows[0].name === initial.name && rows[0].author.id === author.id) {
                assert.match(rows[0].id, viewId);
                key = { id: rows[0].id };
            }
        }
        if (key) assert.deepEqual(await mutate(owner, 'Delete', key), key);
        assert.deepEqual(await list(), empty);
    }
    return { denials, subscriptions, remaining: 0 };
};
