'use strict';

// Run after the screenshot and before the owner deletes the temporary issue.
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { readFileSync, writeFileSync } = require('node:fs');
const { E7_BASE: base, E7_ROOT: root, E7_LABEL: label, CE_CHECKOUT: checkout } = process.env;
const { owner, outsider } = JSON.parse(readFileSync(process.env.E7_CREDS));
const { id: project, iid: retained } = JSON.parse(readFileSync(root + '/ui.json'));
const iid = Number(readFileSync(root + '/disposable', 'utf8'));
const kind = process.argv[2];
const round = process.env.E8_REPLAY === '1' ? 'B' : 'A';
const projectPath = '/api/v4/projects/' + project;
const path = projectPath + '/issues/' + iid;
const statuses = [];
let queries;
const text = 'Check ' + round;
const notes = path + '/notes';
const awards = path + '/award_emoji';

function id(value) {
    assert.ok(Number.isSafeInteger(value) && value > 0);
    return value;
}

async function request(actor, method, url, status, input) {
    const reply = await fetch(base + url, {
        method, redirect: 'manual', signal: AbortSignal.timeout(30000),
        headers: { 'PRIVATE-TOKEN': actor.token, 'Content-Type': 'application/json' },
        body: JSON.stringify(input),
    });
    statuses.push(reply.status);
    assert.equal(reply.status, status);
    if (status === 204 || status === 304) {
        assert.equal(await reply.text(), '');
        return;
    }
    const data = await reply.json();
    if (actor === outsider && status === 404) {
        assert.deepEqual(Object.keys(data), ['message']);
        assert.match(data.message, /^(404 )?((project|issue|todo|note) )?not found$/i);
    }
    return data;
}

const get = url => request(owner, 'GET', url, 200);
const create = (url, input) => request(owner, 'POST', url, 201, input);
const edit = (url, input) => request(owner, 'PUT', url, 200, input);
const remove = url => request(owner, 'DELETE', url, 204);
const deny = (method, url, input) => request(outsider, method, url, 404, input);
const gone = url => request(owner, 'GET', url, 404);

function checkNote(issue, note, body) {
    assert.equal(note.body, body);
    assert.equal(note.author.username, owner.username);
    assert.equal(note.author.id, Number(owner.id));
    assert.equal(note.noteable_type, 'Issue');
    assert.equal(note.noteable_id, issue.id);
    assert.equal(note.noteable_iid, iid);
    assert.equal(note.project_id, project);
    assert.equal(note.system, false);
    return id(note.id);
}

async function noComments() {
    const rows = await get(notes);
    assert.ok(rows.every(row => row.system === true));
    assert.equal((await get(path)).user_notes_count, 0);
}

async function issueNotes(issue) {
    await deny('POST', notes, { body: 'Denied' });
    await noComments();
    const created = await create(notes, { body: text });
    const key = checkNote(issue, created, text);
    const url = notes + '/' + key;
    await deny('GET', url);
    const edited = text + ' edited';
    assert.equal(checkNote(issue, await edit(url, { body: edited }), edited), key);
    const before = await get(url);
    assert.equal(checkNote(issue, before, edited), key);
    assert.equal(before.created_at, created.created_at);
    await deny('PUT', url, { body: 'Denied' });
    await deny('DELETE', url);
    assert.deepEqual(await get(url), before);
    await remove(url);
    await gone(url);
    await noComments();
    return { body: edited, remaining: 0 };
}

async function issueDiscussions(issue) {
    const url = path + '/discussions';
    await deny('POST', url, { body: 'Denied' });
    await noComments();
    const thread = await create(url, { body: text });
    assert.match(thread.id, /^[a-f0-9]{40}$/);
    assert.equal(thread.individual_note, false);
    assert.equal(thread.notes.length, 1);
    const first = checkNote(issue, thread.notes[0], text);
    const item = url + '/' + thread.id;
    await deny('GET', item);
    await deny('GET', item + '/notes');
    await deny('POST', item + '/notes', { body: 'Denied' });
    const before = await get(item);
    assert.equal(before.id, thread.id);
    assert.deepEqual(before.notes, thread.notes);
    const body = text + ' reply';
    const second = checkNote(issue, await create(item + '/notes', { body }), body);
    assert.notEqual(first, second);
    const after = await get(item);
    assert.equal(after.id, thread.id);
    assert.equal(after.individual_note, false);
    const replies = await get(item + '/notes');
    assert.deepEqual(replies, after.notes);
    assert.equal(replies.length, 2);
    assert.equal(checkNote(issue, replies[0], text), first);
    assert.equal(checkNote(issue, replies[1], body), second);
    await remove(notes + '/' + second);
    await remove(notes + '/' + first);
    await gone(item);
    await noComments();
    return { bodies: replies.map(n => n.body), remaining: 0 };
}

function checkAward(issue, row, name) {
    assert.equal(row.awardable_id, issue.id);
    assert.equal(row.awardable_type, 'Issue');
    assert.equal(row.name, name);
    assert.equal(row.user.id, Number(owner.id));
    assert.equal(row.user.username, owner.username);
    return id(row.id);
}

async function issueReactions(issue) {
    const name = 'rocket';
    await deny('POST', awards, { name });
    assert.deepEqual(await get(awards), []);
    const row = await create(awards, { name });
    const url = awards + '/' + checkAward(issue, row, name);
    await deny('GET', url);
    await deny('DELETE', url);
    assert.deepEqual(await get(url), row);
    assert.deepEqual(await get(awards), [row]);
    await remove(url);
    await gone(url);
    assert.deepEqual(await get(awards), []);
    return { name, remaining: 0 };
}

async function issueLabels() {
    const labels = projectPath + '/labels';
    const initial = { name: 'e8-' + round, description: text, color: '#336699' };
    const updated = { ...initial, name: initial.name + '-edited', color: '#113355' };
    function check(row, expected) {
        for (const key of Object.keys(expected)) assert.equal(row[key], expected[key]);
        assert.equal(row.is_project_label, true);
        return id(row.id);
    }
    assert.deepEqual(await get(labels), []);
    await deny('POST', labels, initial);
    assert.deepEqual(await get(labels), []);
    const key = check(await create(labels, initial), initial);
    const url = labels + '/' + initial.name;
    assert.equal(check(await get(url), initial), key);
    assert.deepEqual((await edit(path, { add_labels: initial.name })).labels, [initial.name]);
    await deny('GET', url);
    await deny('PUT', url, { new_name: 'Denied' });
    await deny('DELETE', url);
    assert.equal(check(await get(url), initial), key);
    assert.deepEqual((await get(path)).labels, [initial.name]);
    assert.equal(check(await edit(url, { new_name: updated.name }), { ...initial, name: updated.name }), key);
    await gone(url);
    assert.equal(check(await edit(labels, { label_id: key, color: updated.color }), updated), key);
    const saved = await get(labels + '/' + key);
    assert.equal(check(saved, updated), key);
    assert.deepEqual((await get(path)).labels, [updated.name]);
    try {
        queries = await require('./planning-queries.cjs').planning('issue_labels', project, saved);
    } finally {
        await remove(labels + '/' + key);
    }
    await gone(labels + '/' + key);
    assert.deepEqual(await get(labels), []);
    assert.deepEqual((await get(path)).labels, []);
    return { name: updated.name, remaining: 0 };
}

async function issueTodos(issue) {
    const todos = '/api/v4/todos';
    const mark = path + '/todo';
    function check(row, state) {
        assert.equal(row.author.username, owner.username);
        assert.equal(row.target_type, 'Issue');
        assert.equal(row.target.id, issue.id);
        assert.equal(row.target.iid, iid);
        assert.equal(row.project.id, project);
        assert.equal(row.action_name, 'marked');
        assert.equal(row.state, state);
        return id(row.id);
    }
    async function onlyPending(key) {
        const rows = await get(todos);
        assert.equal(rows.length, 1);
        assert.equal(check(rows[0], 'pending'), key);
    }
    assert.deepEqual(await get(todos), []);
    await deny('POST', mark);
    assert.deepEqual(await request(outsider, 'GET', todos, 200), []);
    const first = check(await create(mark), 'pending');
    await request(owner, 'POST', mark, 304);
    const url = todos + '/' + first + '/mark_as_done';
    await deny('POST', url);
    await onlyPending(first);
    assert.equal(check(await create(url), 'done'), first);
    assert.deepEqual(await get(todos), []);
    const next = check(await create(mark), 'pending');
    assert.notEqual(next, first);
    // CE marks every pending reminder for this synthetic account.
    await onlyPending(next);
    await request(owner, 'POST', todos + '/mark_as_done', 204);
    assert.deepEqual(await get(todos), []);
    const done = await get(todos + '?project_id=' + project + '&state=done');
    assert.deepEqual(done.map(row => check(row, 'done')).sort(), [first, next].sort());
    return { done: done.length, remaining: 0 };
}

const pin = '1d622aeef067af01274e9569ac3760c8c15c7e1d';
const assets = 'app/assets/javascripts/';
const workItems = assets + 'work_items/graphql/';
function document(path) {
    return execFileSync('git', ['-C', checkout, 'show', pin + ':' + path + '.graphql'], { encoding: 'utf8' });
}
async function mutation(actor, field, query, input) {
    const reply = await request(actor, 'POST', '/api/graphql', 200, { query, variables: { input } });
    if (actor === outsider) {
        assert.deepEqual(reply.data, { [field]: null });
        assert.deepEqual(reply.errors.map(e => [e.path, e.message]), [[[field],
            "The resource that you are attempting to access does not exist or you don't have permission to perform this action",
        ]]);
        return;
    }
    assert.equal(reply.errors, undefined);
    const result = reply.data[field];
    if (field !== 'destroyNote') assert.deepEqual(result.errors, []);
    return result;
}

async function graphqlReactions(issue) {
    const query = document(workItems + 'update_award_emoji.mutation');
    const input = { awardableId: 'gid://gitlab/WorkItem/' + issue.id, name: 'heart' };
    const toggle = user => mutation(user, 'awardEmojiToggle', query, input);
    assert.deepEqual(await get(awards), []);
    const added = await toggle(owner);
    assert.equal(added.toggledOn, true);
    const before = await get(awards);
    assert.equal(before.length, 1);
    checkAward(issue, before[0], input.name);
    await toggle(outsider);
    assert.deepEqual(await get(awards), before);
    const removed = await toggle(owner);
    assert.equal(removed.toggledOn, false);
    assert.deepEqual(await get(awards), []);
    return { toggled: [added.toggledOn, removed.toggledOn], remaining: 0 };
}

async function graphqlNotes(issue) {
    const fragments = [
        workItems + 'notes/work_item_note.fragment',
        assets + 'graphql_shared/fragments/user.fragment',
        workItems + 'award_emoji.fragment',
    ].map(document).join('\n');
    const mcp = document('app/graphql/queries/mcp/notes/create_note.mutation');
    const add = document(workItems + 'notes/create_work_item_note.mutation') + '\n' + fragments;
    const update = document(workItems + 'notes/update_work_item_note.mutation') + '\n' + fragments;
    const destroy = document(workItems + 'notes/delete_work_item_notes.mutation');
    const input = { noteableId: 'gid://gitlab/WorkItem/' + issue.id, body: text };
    for (const query of [mcp, add]) {
        await mutation(outsider, 'createNote', query, input);
        await noComments();
        const { note } = await mutation(owner, 'createNote', query, input);
        assert.match(note.id, /^gid:\/\/gitlab\/Note\/[1-9]\d*$/);
        const key = id(Number(note.id.split('/').pop()));
        const url = notes + '/' + key;
        assert.equal(checkNote(issue, await get(url), text), key);
        const visible = query === mcp ? note : note.discussion.notes.nodes[0];
        assert.equal(visible.id, note.id);
        assert.equal(visible.author.username, owner.username);
        assert.equal(visible.body, text);
        assert.equal(visible.internal, false);
        const change = { id: note.id, body: text + ' edited' };
        const edited = (await mutation(owner, 'updateNote', update, change)).note;
        assert.equal(edited.id, note.id);
        assert.equal(edited.body, change.body);
        assert.equal(edited.author.username, owner.username);
        assert.equal(edited.lastEditedBy.username, owner.username);
        assert.ok(edited.lastEditedAt);
        const before = await get(url);
        assert.equal(checkNote(issue, before, change.body), key);
        await mutation(outsider, 'updateNote', update, { id: note.id, body: 'Denied' });
        await mutation(outsider, 'destroyNote', destroy, { id: note.id });
        assert.deepEqual(await get(url), before);
        assert.deepEqual(await mutation(owner, 'destroyNote', destroy, { id: note.id }), { note: null });
        await gone(url);
        await noComments();
    }
    return { clients: ['mcp', 'work_item'], remaining: 0 };
}

const scenarios = {
    issue_notes: issueNotes, issue_discussions: issueDiscussions, issue_reactions: issueReactions,
    issue_labels: issueLabels, issue_todos: issueTodos,
    graphql_notes: graphqlNotes, graphql_reactions: graphqlReactions,
    graphql_saved_views: issue => require('./saved-views.cjs')({
        checkout, owner, outsider, fullPath: owner.username + '/' + label + '-ui', issue, request, round,
    }),
};

async function run() {
    assert.match(base, /^https:\/\/127\.0\.0\.1:1844[67]$/);
    assert.match(label, /^e7[a-f0-9]{8}$/);
    assert.match(owner.username, /^e8[a-f0-9]{12}owner$/);
    assert.ok(Object.hasOwn(scenarios, kind));
    id(project);
    assert.ok(id(iid) > id(retained));
    const repo = await get(projectPath);
    assert.equal(repo.visibility, 'private');
    assert.equal(repo.path_with_namespace, owner.username + '/' + label + '-ui');
    const issue = await get(path);
    id(issue.id);
    assert.equal(issue.iid, iid);
    assert.equal(issue.project_id, project);
    assert.equal(issue.title, round === 'A' ? 'Disposable' : 'Round B retry');
    assert.equal(issue.author.username, owner.username);
    const observed = await scenarios[kind](issue);
    writeFileSync(root + '/detail.json', JSON.stringify({ kind, round, iid, observed, queries }));
}

run().catch(error => {
    console.error('E8', kind, error.name, statuses);
    process.exitCode = 1;
}).finally(() => writeFileSync(root + '/statuses', statuses.join('\n') + '\n'));
