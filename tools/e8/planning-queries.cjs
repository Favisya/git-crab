'use strict';

// Run the original CE selections while the REST planning item still exists.
const { deepStrictEqual: eq, match, ok } = require('node:assert');
const { createHash } = require('node:crypto');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { operationLoader } = require('../../tests/compat/graphql_catalog.cjs');
const pins = require('./planning-queries.json');
const gid = (type, id) => {
    ok(Number.isSafeInteger(id) && id > 0);
    return 'gid://gitlab/' + type + '/' + id;
};

function documents(checkout) {
    const gql = require(process.env.E8_GRAPHQL_MODULE || join(checkout, 'node_modules/graphql'));
    eq(gql.version, '16.11.0');
    const load = operationLoader(gql, checkout);
    return name => {
        const [source, hash] = pins[name];
        const { query } = load({ name, source, kind: 'query' });
        const digest = createHash('sha256').update(query).digest('hex');
        eq(digest, hash);
        return { query, digest };
    };
}

async function planning(kind, scope, row) {
    const { E7_BASE: base, E7_CREDS: credentials, E7_LABEL: label, CE_CHECKOUT: checkout } = process.env;
    match(base, /^https:\/\/127\.0\.0\.1:1844[67]$/);
    match(label, /^e7[a-f0-9]{8}$/);
    ok(['issue_labels', 'group_labels', 'project_milestones', 'group_milestones'].includes(kind));
    const { owner, outsider } = JSON.parse(readFileSync(credentials));
    match(owner.username, /^e8[a-f0-9]{12}owner$/);
    ok(owner.token && outsider.token && owner.token !== outsider.token && owner.username !== outsider.username);
    const load = documents(checkout);
    const isProject = !kind.startsWith('group_');
    const root = isProject ? 'project' : 'group';
    const fullPath = isProject
        ? owner.username + '/' + label + (kind === 'issue_labels' ? '-ui' : '-git')
        : label + '-team' + (process.env.E8_REPLAY === '1' ? '-b' : '');
    const id = gid(isProject ? 'Project' : 'Group', scope);
    const results = {};
    async function check(name, key, variables, selection) {
        const { query, digest } = load(name);
        ok(pins[name][2].includes(kind) && !Object.hasOwn(results, name));
        const body = JSON.stringify({ query, operationName: name, variables: { fullPath, ...variables } });
        const send = actor => fetch(base + '/api/graphql', {
            method: 'POST', redirect: 'manual', signal: AbortSignal.timeout(30000), body,
            headers: { 'PRIVATE-TOKEN': actor.token, 'Content-Type': 'application/json' },
        });
        const result = results[name] = { document_sha256: digest, role: 'owner', status: null,
            outsider: null, matched: false, outsider_matched: false };
        // Only pinned reads run here. Preserve each role's failure so the
        // evaluator rejects that document without discarding the REST cycle.
        for (const [actor, code, matched] of [[owner, 'status', 'matched'], [outsider, 'outsider', 'outsider_matched']]) {
            try {
                const response = await send(actor);
                result[code] = response.status;
                eq(response.status, 200);
                const reply = await response.json();
                if (actor === outsider) {
                    eq(reply, { data: { [key]: null } });
                } else {
                    const expected = typeof selection === 'function' ? selection(reply.data[key]) : selection;
                    eq(reply, { data: { [key]: { id, ...expected } } });
                }
                result[matched] = true;
            } catch (error) {
                // Assertion values may contain private response data.
                console.error('E8 planning document', name, code, result[code], error.name);
            }
        }
    }

    if (kind.endsWith('_labels')) {
        const title = row.name;
        const brief = { id: gid(isProject ? 'ProjectLabel' : 'GroupLabel', row.id), title };
        const label = { ...brief, description: row.description, color: row.color, textColor: row.text_color };
        eq(label.textColor, '#FFFFFF');
        const labels = { nodes: [label] };
        await check('BoardLabels', root, { isGroup: !isProject, isProject, searchTerm: title }, { labels });
        await check(root + 'Labels', 'namespace', { searchTerm: title }, { labels });
        for (const name of ['mcpSearchLabels', 'mcpSearchLabelsV020']) {
            await check(name, root, { isProject, search: title }, { labels: { nodes: [brief] } });
        }
    } else {
        const { title, state, iid } = row;
        const brief = { id: gid('Milestone', row.id), title };
        const milestones = { nodes: [brief] };
        const webPath = (isProject ? '/' : '/groups/') + fullPath + '/-/milestones/' + iid;
        const startDate = row.start_date, dueDate = row.due_date;
        const expired = row.expired;
        eq(expired, Date.parse(dueDate) < Date.parse(new Date().toISOString().slice(0, 10)));
        await check(isProject ? 'ProjectBoardMilestones' : 'GroupBoardMilestones', 'namespace',
            { searchTerm: title, state }, { milestones });
        if (isProject) {
            await check('boardProjectMilestones', root, { state, searchTitle: title, includeAncestors: true },
                { milestones: { edges: [{ node: brief }] } });
        }
        await check(root + 'Milestones', 'namespace', { title, state },
            { attributes: { nodes: [{ ...brief, state, expired, dueDate, webUrl: webPath }] } });
        await check('searchMilestones', root, { isProject, search: title, state }, { milestones });
        await check('boardInheritedMilestones', root, { isProject, search: title },
            { milestones: { nodes: [{ ...brief, expired, state, startDate, dueDate, webPath, projectMilestone: isProject }] } });
        await check('mcpListMilestones', root,
            { isProject, searchTitle: title, state, includeAncestors: true, includeDescendants: true, first: 1 },
            data => {
                const { endCursor } = data.milestones.pageInfo;
                ok(typeof endCursor === 'string' && endCursor.length > 0);
                return { milestones: { pageInfo: { hasNextPage: false, endCursor },
                    nodes: [{ ...brief, iid: String(iid), description: row.description, state, dueDate, startDate, webPath }] } };
            });
    }
    eq(Object.keys(results).sort(), Object.keys(pins).filter(name => pins[name][2].includes(kind)).sort());
    return results;
}

module.exports = { planning, documents };
if (require.main === module) {
    const [kind, scope] = process.argv.slice(2);
    planning(kind, Number(scope), JSON.parse(readFileSync(join(process.env.E7_ROOT, 'response'))))
        .then(report => console.log(JSON.stringify(report)))
        .catch(error => { console.error('E8 planning', kind, error.name); process.exitCode = 1; });
}
