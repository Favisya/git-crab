'use strict';

// Exercise both clients on the private Git project without starting a pipeline.
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { readFileSync, writeFileSync } = require('node:fs');

const { E7_BASE: base, E7_ROOT: root, E7_LABEL: label, CE_CHECKOUT: checkout } = process.env;
const credentials = JSON.parse(readFileSync(process.env.E7_CREDS));
const project = readFileSync(root + '/git/id', 'utf8').trim();
const schedules = '/api/v4/projects/' + project + '/pipeline_schedules';
const ref = 'refs/heads/' + (process.env.E8_REPLAY === '1' ? 'feature-07' : 'feature-06');
const statuses = [];
const deniedMutations = [];
const pipelineCounts = [];

async function request(role, method, path, status, input) {
    const response = await fetch(base + path, {
        method, signal: AbortSignal.timeout(30000), redirect: 'manual',
        headers: { 'PRIVATE-TOKEN': credentials[role].token, 'Content-Type': 'application/json' },
        body: JSON.stringify(input),
    });
    statuses.push(response.status);
    assert.equal(response.status, status);
    if (status >= 400) {
        assert.doesNotMatch(await response.text(), /E8_SCHEDULE_VALUE|fixture-before|fixture-after/);
    } else if (status !== 204) {
        return response.json();
    }
}

function get(path, role = 'owner') {
    return request(role, 'GET', path, 200);
}

async function mutate(role, file, field, variables, expected) {
    const pin = '1d622aeef067af01274e9569ac3760c8c15c7e1d';
    const path = 'app/assets/javascripts/ci/pipeline_schedules/graphql/mutations/';
    const query = execFileSync('git', ['-C', checkout, 'show', pin + ':' + path + file + '.mutation.graphql'], { encoding: 'utf8' });
    const reply = await request(role, 'POST', '/api/graphql', 200, { query, variables });
    if (expected === null) {
        assert.deepEqual(reply.data, { [field]: null });
        assert.deepEqual(reply.errors.map(e => e.message), [
            "The resource that you are attempting to access does not exist or you don't have permission to perform this action",
        ]);
        deniedMutations.push(field);
    } else {
        assert.deepEqual(reply, { data: { [field]: { errors: [], ...expected } } });
    }
}

function checkSchedule(row, id, description, cron, role) {
    assert.ok(Number.isSafeInteger(id) && id > 0);
    assert.equal(row.id, id);
    assert.equal(row.active, false);
    assert.equal(row.ref, ref);
    assert.equal(row.description, description);
    assert.equal(row.cron, cron);
    assert.equal(row.cron_timezone, 'UTC');
    assert.equal(row.owner.id, Number(credentials[role].id));
    assert.equal(row.owner.username, credentials[role].username);
}

async function verifyRemoved(path) {
    await request('owner', 'GET', path, 404);
    assert.deepEqual(await get(schedules), []);
}

async function checkRuns(path) {
    const runs = await get(path + '/pipelines');
    assert.deepEqual(runs, []);
    pipelineCounts.push(runs.length);
}

async function byRest() {
    const initial = { description: label + '-rest', ref, cron: '0 9 1 1 *', cron_timezone: 'UTC', active: false };
    const edit = { description: label + '-rest-updated', cron: '15 10 1 1 *', active: false };
    await request('outsider', 'POST', schedules, 404, initial);
    assert.deepEqual(await get(schedules), []);
    const created = await request('developer', 'POST', schedules, 201, initial);
    checkSchedule(created, created.id, initial.description, initial.cron, 'developer');
    const path = schedules + '/' + created.id;
    await request('outsider', 'GET', path, 404);
    const edited = await request('developer', 'PUT', path, 200, edit);
    checkSchedule(edited, created.id, edit.description, edit.cron, 'developer');
    const before = await get(path, 'developer');
    checkSchedule(before, created.id, edit.description, edit.cron, 'developer');

    const moved = await request('owner', 'POST', path + '/take_ownership', 201);
    checkSchedule(moved, created.id, edit.description, edit.cron, 'owner');
    const retry = await request('owner', 'POST', path + '/take_ownership', 200);
    checkSchedule(retry, created.id, edit.description, edit.cron, 'owner');
    assert.equal(retry.next_run_at, before.next_run_at);
    const variables = path + '/variables';
    const first = { key: 'E8_SCHEDULE_VALUE', value: 'fixture-before', variable_type: 'env_var', raw: false };
    const last = { ...first, value: 'fixture-after', variable_type: 'file' };
    const item = variables + '/' + first.key;
    const added = await request('owner', 'POST', variables, 201, { key: first.key, value: first.value });
    assert.deepEqual(added, first);
    assert.deepEqual(await get(item), first);
    const snapshot = await get(path);
    assert.deepEqual(snapshot.variables, [first]);
    const hidden = await get(path, 'developer');
    assert.ok(!Object.hasOwn(hidden, 'variables'));
    await request('developer', 'POST', path + '/take_ownership', 403);
    await request('developer', 'PUT', path, 403, { description: 'Denied', active: false });
    await request('developer', 'POST', variables, 403, { key: 'E8_DENIED', value: 'blocked' });
    await request('developer', 'GET', item, 403);
    await request('developer', 'PUT', item, 403, { value: 'blocked' });
    await request('developer', 'DELETE', item, 403);
    await request('developer', 'DELETE', path, 403);
    assert.deepEqual(await get(path), snapshot);
    assert.deepEqual(await get(item), first);

    const updated = await request('owner', 'PUT', item, 200, { value: last.value, variable_type: last.variable_type });
    assert.deepEqual(updated, last);
    assert.deepEqual(await get(item), last);
    assert.deepEqual(await request('owner', 'DELETE', item, 202), last);
    await request('owner', 'GET', item, 404);
    assert.deepEqual((await get(path)).variables, []);
    await request('outsider', 'GET', path + '/pipelines', 404);
    await checkRuns(path);
    await request('owner', 'DELETE', path, 204);
    await verifyRemoved(path);
    return { id: created.id, owner: moved.owner, variableTypes: [added.variable_type, updated.variable_type] };
}

async function byGraphql(rest) {
    const create = {
        projectPath: credentials.owner.username + '/' + label + '-git', ref, active: false,
        description: label + '-graphql', cron: '0 8 1 1 *', cronTimezone: 'UTC', clientMutationId: 'e8-new',
    };
    const createArgs = ['create_pipeline_schedule', 'pipelineScheduleCreate', { input: create }];
    await mutate('outsider', ...createArgs, null);
    assert.deepEqual(await get(schedules), []);
    await mutate('developer', ...createArgs, { clientMutationId: create.clientMutationId });
    const rows = await get(schedules);
    assert.equal(rows.length, 1);
    const { id } = rows[0];
    assert.notEqual(id, rest.id);
    checkSchedule(rows[0], id, create.description, create.cron, 'developer');
    const path = schedules + '/' + id;
    const gid = { id: 'gid://gitlab/Ci::PipelineSchedule/' + id };
    const edit = { ...gid, description: label + '-graphql-updated', cron: '15 11 1 1 *', active: false, clientMutationId: 'e8-edit' };
    const updateArgs = ['update_pipeline_schedule', 'pipelineScheduleUpdate', { input: edit }];
    const initial = await get(path, 'developer');
    await mutate('owner', ...updateArgs, null);
    assert.deepEqual(await get(path, 'developer'), initial);
    await mutate('developer', ...updateArgs, { clientMutationId: edit.clientMutationId });
    const edited = await get(path, 'developer');
    checkSchedule(edited, id, edit.description, edit.cron, 'developer');

    const transfer = ['take_ownership', 'pipelineScheduleTakeOwnership', gid];
    const remove = ['delete_pipeline_schedule', 'pipelineScheduleDelete', gid];
    await mutate('owner', ...transfer, {
        pipelineSchedule: { ...gid, owner: { id: 'gid://gitlab/User/' + rest.owner.id, name: rest.owner.name } },
    });
    const moved = await get(path);
    checkSchedule(moved, id, edit.description, edit.cron, 'owner');
    assert.equal(moved.next_run_at, edited.next_run_at);
    await mutate('developer', ...transfer, null);
    await mutate('developer', ...remove, null);
    assert.deepEqual(await get(path), moved);
    await checkRuns(path);
    await mutate('owner', ...remove, { clientMutationId: null });
    await verifyRemoved(path);
}

async function run() {
    assert.match(base, /^https:\/\/127\.0\.0\.1:1844[67]$/);
    assert.match(label, /^e7[a-f0-9]{8}$/);
    assert.match(project, /^[1-9]\d*$/);
    assert.match(credentials.owner.username, /^e8[0-9a-f]{12}owner$/);
    const repo = await get('/api/v4/projects/' + project);
    assert.equal(repo.visibility, 'private');
    assert.equal(repo.path_with_namespace, credentials.owner.username + '/' + label + '-git');
    const name = ref.slice('refs/heads/'.length);
    const branch = await get('/api/v4/projects/' + project + '/repository/branches/' + name, 'developer');
    assert.equal(branch.name, name);
    assert.equal(branch.protected, false);
    assert.deepEqual(await get(schedules), []);
    const rest = await byRest();
    await byGraphql(rest);
    const observed = { ref, variableTypes: rest.variableTypes, pipelineCounts, deniedMutations };
    writeFileSync(root + '/detail.json', JSON.stringify({ observed }));
}

run().catch(error => {
    console.error('E8 ci_schedules', error.name, statuses);
    process.exitCode = 1;
}).finally(() => writeFileSync(root + '/statuses', statuses.join('\n') + '\n'));
