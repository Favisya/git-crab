'use strict';

// Use the pinned Apollo server documents from the schema inventory. Validate
// concrete synthetic data on each side, including after the foreign restore.
const { deepStrictEqual: eq, ok, match } = require('node:assert');
const { createHash } = require('node:crypto');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const pins = require('./project-queries.json');
const { operationLoader } = require('../../tests/compat/graphql_catalog.cjs');
const denied = "The resource that you are attempting to access does not exist or you don't have permission to perform this action";
const gid = (type, value) => 'gid://gitlab/' + type + '/' + value;
const only = rows => { eq(rows.length, 1); return rows[0]; };
const ids = rows => rows.map(row => row.id).sort();
const time = value => ok(typeof value === 'string' && Number.isFinite(Date.parse(value)));
const positive = n => { ok(Number.isSafeInteger(n) && n > 0); return n; };
const one = (rows, key, value) => only(rows.filter(row => row[key] === value));
const emptyPage = { startCursor: null, endCursor: null, hasNextPage: false, hasPreviousPage: false };

// Reject truncated selections, including those nested inside named fragments.
// Nullable branches and polymorphic fields get operation-specific checks below.
function shape(gql, query, variables, data) {
    const parsed = gql.parse(query);
    const op = gql.getOperationAST(parsed);
    eq(op.operation, 'query');
    const vars = { ...variables };
    for (const v of op.variableDefinitions) {
        const name = v.variable.name.value;
        if (!(name in vars) && v.defaultValue) vars[name] = gql.valueFromASTUntyped(v.defaultValue);
        if (v.type.kind === 'NonNullType') ok(vars[name] != null);
    }
    const fragments = new Map(parsed.definitions.filter(d => d.kind === 'FragmentDefinition')
        .map(d => [d.name.value, d.selectionSet]));
    function visit(set, row) {
        if (!set || row === null) return;
        if (Array.isArray(row)) return row.forEach(value => visit(set, value));
        for (const field of set.selections) {
            if (gql.getDirectiveValues(gql.GraphQLSkipDirective, field, vars)?.if
                || gql.getDirectiveValues(gql.GraphQLIncludeDirective, field, vars)?.if === false) continue;
            if (field.kind === 'FragmentSpread') visit(fragments.get(field.name.value), row);
            else if (field.kind === 'Field') {
                const key = (field.alias || field.name).value;
                ok(Object.hasOwn(row, key));
                visit(field.selectionSet, row[key]);
            }
        }
    }
    visit(op.selectionSet, data);
}

function client(gql, checkout, request) {
    const load = operationLoader(gql, checkout);
    const results = {};
    async function check(name, variables, root, verify, hidden = { [root]: null }) {
        ok(Object.hasOwn(pins, name) && !Object.hasOwn(results, name));
        const row = results[name] = { role: 'owner', matched: false, outsider_matched: false };
        try {
            const [source, hash] = pins[name];
            const { query } = load({ name, source, kind: 'query' });
            row.document_sha256 = createHash('sha256').update(query).digest('hex');
            eq(row.document_sha256, hash);
            const payload = { query, operationName: name, variables };
            const member = await request('owner', '/api/graphql', payload);
            const other = await request('outsider', '/api/graphql', payload);
            row.status = member.status;
            row.outsider = other.status;
            eq(member.status, 200);
            eq(other.status, 200);
            const expected = { data: hidden };
            function denial(path, field) {
                const pos = query.indexOf(field);
                ok(pos > 0);
                const lines = query.slice(0, pos).split('\n');
                return { message: denied, path,
                    locations: [{ line: lines.length, column: lines.at(-1).length + 1 }] };
            }
            if (root === 'workItem') expected.errors = [denial(['workItem'], 'workItem(')];
            if (name === 'getUserWorkItemsPreferences') {
                expected.errors = [
                    denial([root, 'workItemPreferences'], 'workItemPreferences('),
                    denial([root, 'workItemPreferencesWithType'], 'workItemPreferencesWithType:'),
                ];
                // The two independent field resolvers can finish in either order.
                other.body.errors.sort((a, b) => a.locations[0].line - b.locations[0].line);
            }
            eq(other.body, expected);
            row.outsider_matched = true;
            eq(Object.keys(member.body), ['data']);
            const data = member.body.data;
            eq(Object.keys(data).sort(), Object.keys(hidden).sort());
            ok(data[root]);
            shape(gql, query, variables, data);
            verify(data[root], data);
            row.matched = true;
        } catch (error) {
            // Assertion values and HTTP bodies can contain private fixture data.
            console.error('E8 document', name, error.name, row.status, row.outsider);
        }
    }
    return { results, check };
}

async function run({ state, yaml }, creds, gql, checkout, request) {
    const { check, results } = client(gql, checkout, request);
    const owner = creds.owner;
    const uid = role => gid('User', positive(creds[role].id));
    const label = state.ui.title.slice('E7 work item '.length);
    match(label, /^e7[0-9a-f]{8}$/);
    const second = state.events === 88;
    ok(second || state.events === 44);
    const project = key => {
        const name = label + '-' + key;
        const number = positive(state.projects[key]);
        return { name, id: gid('Project', number), path: owner.username + '/' + name,
            api: '/api/v4/projects/' + number };
    };
    const git = project('git'), ci = project('ci'), ui = project('ui');
    const rest = async path => {
        const row = await request('owner', path);
        eq(row.status, 200);
        return row.body;
    };
    const read = (repo, name, vars, verify, root = 'project') =>
        check(name, vars, root, value => { eq(value.id, repo.id); verify(value); });

    function summary(p) {
        eq(p.id, ui.id);
        eq([p.name, p.path, p.fullPath, p.visibility], [ui.name, ui.name, ui.path, 'private']);
        eq([p.archived, p.markedForDeletion, p.userPermissions.archiveProject], [false, false, true]);
        eq([p.openIssuesCount, p.openMergeRequestsCount, p.maxAccessLevel.integerValue], [2, 0, 50]);
        time(p.createdAt);
    }
    await read(ui, 'getProjectByPath', { fullPath: ui.path }, summary);
    // Apollo resolves deployKeys locally. Its server request only selects the project ID.
    await read(git, 'getDeployKeys', { projectPath: git.path }, p => eq(p, { id: git.id }));
    await read(git, 'GetProjectPagesDeployments', { fullPath: git.path, first: 10 }, p => {
        eq(p.fullPath, git.path);
        eq(p.pagesDeployments, { count: 0, nodes: [], pageInfo: emptyPage });
    });
    for (const name of ['exploreProjects', 'getYourWorkProjects']) {
        const mine = name === 'getYourWorkProjects';
        const vars = { search: ui.name, first: 10, ...(mine ? { membership: true } : {}) };
        await check(name, vars, 'projects', result => {
            summary(only(result.nodes));
            eq(result.pageInfo.hasNextPage, false);
            eq(result.pageInfo.hasPreviousPage, false);
            if (mine) eq(result.count, 1);
        }, { projects: { nodes: [], pageInfo: emptyPage, ...(mine ? { count: 0 } : {}) } });
    }
    await check('searchUserGroupsAndProjects', { username: owner.username, search: ui.name },
        'projects', (result, data) => {
            eq(data.user, { id: uid('owner'), groups: { nodes: [] } });
            for (const repo of [git, ui, ci, project('registry')]) {
                const row = one(result.nodes, 'id', repo.id);
                eq(row.name, repo.name);
                eq(row.nameWithNamespace, owner.username + ' / ' + repo.name);
                eq(new URL(row.webUrl).pathname, '/' + repo.path);
            }
        }, { projects: { nodes: [] }, user: { id: uid('owner'), groups: null } });
    await read(git, 'usersAutocomplete',
        { fullPath: git.path, search: creds.developer.username, isProject: true }, p => {
            const found = only(p.autocompleteUsers);
            eq([found.id, found.username], [uid('developer'), creds.developer.username]);
        });
    await read(ui, 'projectGenerateDescriptionPermissions', { fullPath: ui.path },
        p => eq(p.userPermissions, { generateDescription: false }), 'namespace');

    await read(git, 'getCommitList', { projectPath: git.path, ref: 'main', first: 3 }, p => {
        const { pageInfo, nodes } = p.repository.commits;
        eq([pageInfo.hasPreviousPage, pageInfo.hasNextPage], [false, true]);
        ok(pageInfo.endCursor);
        eq(nodes.map(n => n.title), ['Commit 63', 'Commit 62', 'Commit 61']);
        eq(nodes[0].sha, state.git.main);
        eq(new Set(ids(nodes)).size, 3);
        for (const row of nodes) {
            eq(row.id, gid('Commit', row.sha));
            eq(row.shortId, row.sha.slice(0, 8));
            eq(row.authorName, 'Benchmark');
            eq(row.webPath, '/' + git.path + '/-/commit/' + row.sha);
        }
    });
    const file = '.gitlab-ci.yml';
    const repoVars = { projectPath: ci.path, ref: 'main' };
    const blob = p => {
        eq(p.repository.empty, false);
        const row = only(p.repository.blobs.nodes);
        // CE Blob#stored_externally? returns nil when the blob has no external storage.
        // Match the same file's getRepositoryFile result, including both nullable fields.
        eq([row.path, row.name, row.storedExternally, row.externalStorage, row.archived],
            [file, file, null, null, false]);
        eq(row.rawTextBlob, yaml);
        ok(row.id && row.rawPath.endsWith('/' + file));
        return row;
    };
    await read(ci, 'getBlobControls', { ...repoVars, filePath: file }, p => {
        eq(p.userPermissions.downloadCode, true);
        ok(blob(p).permalinkPath.includes(state.ci.sha));
    });
    await read(ci, 'getBlobInfo', { ...repoVars, filePath: [file], shouldFetchRawText: true },
        p => eq(blob(p).size, String(Buffer.byteLength(yaml))));
    await read(ci, 'getPaginatedTree', { ...repoVars, path: '' }, p => {
        const tree = p.repository.paginatedTree;
        eq(tree.pageInfo.hasNextPage, false);
        const root = only(tree.nodes);
        eq(root.trees.nodes, []);
        eq(root.submodules.nodes, []);
        eq(root.blobs.nodes.map(n => n.path).sort(), [file, 'README.md', 'payload.bin']);
        for (const node of root.blobs.nodes) {
            eq(node.path, node.name);
            match(node.sha, /^[a-f0-9]{40}$/);
        }
    });
    const commit = c => {
        eq(c.sha, state.ci.sha);
        eq(c.id, gid('Commit', c.sha));
        eq(c.title, 'Verify artifact across two stages');
        eq(c.authorName, 'CI Benchmark');
        eq(c.webPath, '/' + ci.path + '/-/commit/' + c.sha);
    };
    await read(ci, 'pathLastCommit', { ...repoVars, path: file }, p => commit(p.repository.lastCommit));
    await read(ci, 'getBlameData',
        { fullPath: ci.path, filePath: file, ref: 'main', fromLine: 1, toLine: 1 }, p => {
            const blame = only(p.repository.blobs.nodes).blame;
            const first = only(blame.groups);
            eq(first.lineno, 1);
            eq(first.span, 1);
            commit(first.commit);
        });

    // Setup failures are local to the scenarios that use the missing object.
    async function section(name, run) {
        try { await run(); } catch (error) { console.error('E8 query fixture', name, error.name); }
    }
    await section('reviews', async () => {
        const rows = await rest(git.api + '/merge_requests?state=opened');
        const expected = second ? ['Review', 'Review-b'] : ['Review'];
        eq(rows.map(m => m.title).sort(), expected);
        const mr = one(rows, 'iid', 1);
        eq([mr.title, mr.source_branch, mr.target_branch], ['Review', 'feature-01', 'main']);
        match(mr.sha, /^[a-f0-9]{40}$/);
        const id = gid('MergeRequest', positive(mr.id));
        const latest = one(rows, 'title', second ? 'Review-b' : 'Review');
        await read(git, 'getPipelineCreationRequests',
            { fullPath: git.path, mergeRequestIid: String(latest.iid) }, p => {
                eq(p.mergeRequest.id, gid('MergeRequest', positive(latest.id)));
                const requests = p.mergeRequest.pipelineCreationRequests;
                // CE and Forge retain completed requests for five minutes.
                if (requests.length === 0) {
                    eq(requests, []);
                    time(latest.created_at);
                    ok(Date.now() - Date.parse(latest.created_at) >= 300000);
                    return;
                }
                const attempt = only(requests);
                match(attempt.id, /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/);
                eq(attempt, { id: attempt.id, status: 'FAILED', error: 'Missing CI config file',
                    userInitiated: false, pipeline: null });
            });
        const vars = { projectPath: git.path, iid: '1' };
        const review = (name, verify) => read(git, name, vars, p => {
            eq(p.mergeRequest.id, id);
            verify(p.mergeRequest, p);
        });
        await review('mergeRequestId', m => {
            eq([m.diffStatsSummary.fileCount, m.commitCount], [1, 22]);
            time(m.preparedAt);
        });
        await review('mergeRequest', m => {
            eq([m.title, m.titleHtml, m.state, m.headPipeline], ['Review', 'Review', 'opened', null]);
            time(m.createdAt);
        });
        await review('mergeChecks', m => {
            eq(m.userPermissions.canMerge, true);
            for (const key of ['NOT_OPEN', 'DRAFT_STATUS'])
                eq(one(m.mergeabilityChecks, 'identifier', key).status, 'SUCCESS');
        });
        await review('mergeWidget', (m, p) => {
            eq([m.diffHeadSha, m.targetBranch, m.autoMergeEnabled], [mr.sha, 'main', false]);
            eq(p.onlyAllowMergeIfPipelineSucceeds, false);
            eq(m.userPermissions.updateMergeRequest, true);
            const commits = m.commitsWithoutMergeCommits.nodes;
            eq(commits.length, 22);
            const head = one(commits, 'sha', mr.sha);
            eq(head.title, 'Push https load 20');
            eq(head.shortId, mr.sha.slice(0, 8));
        });
        const path = { fullPath: git.path, iid: '1' };
        await read(git, 'getMrAssignees', path, p => {
            const m = p.issuable;
            eq(m.id, id);
            eq([m.author.id, m.author.username], [uid('developer'), creds.developer.username]);
            eq(m.assignees.nodes, []);
            eq(m.userPermissions.canMerge, true);
        }, 'namespace');
        await read(git, 'getMrParticipants', { ...path, getStatus: true }, p => {
            eq(p.issuable.id, id);
            const people = p.issuable.participants.nodes;
            eq(ids(people), [uid('developer'), uid('owner')].sort());
            for (const role of ['developer', 'owner']) eq(one(people, 'id', uid(role)).username, creds[role].username);
        }, 'namespace');
        function list(nodes) {
            eq(ids(nodes), rows.map(row => gid('MergeRequest', row.id)).sort());
            for (const row of rows) {
                const value = one(nodes, 'id', gid('MergeRequest', row.id));
                eq(String(value.iid), String(row.iid));
                eq(value.title, row.title);
                eq(value.webPath, '/' + git.path + '/-/merge_requests/' + row.iid);
                eq(value.author.username, creds.developer.username);
                eq(value.project.id, git.id);
                eq(value.assignees.nodes, []);
            }
        }
        await read(git, 'getOpenMrsForBlobPath', { projectPath: git.path, targetBranch: ['main'],
            blobPath: 'file-00.bin', createdAfter: new Date(Date.parse(mr.created_at) - 60000).toISOString() }, p => {
            eq(p.mergeRequests.count, rows.length);
            list(p.mergeRequests.nodes);
        });
        await read(git, 'getProjectMergeRequests', { fullPath: git.path, state: 'opened',
            isSignedIn: true, firstPageSize: 10 }, p => {
            list(p.mergeRequests.nodes);
            eq(p.mergeRequests.pageInfo.hasNextPage, false);
            for (const m of p.mergeRequests.nodes) {
                eq([m.state, m.targetBranch, m.draft, m.commitCount], ['opened', 'main', false, 22]);
                eq(m.project.repository.rootRef, 'main');
            }
        }, 'namespace');
    });

    await section('pipeline', async () => {
        const first = positive(state.pipelines.first);
        const vars = { projectPath: ci.path, iid: second ? '23' : '1' };
        const full = { fullPath: ci.path, iid: vars.iid };
        const pipeline = (name, variables, verify) => read(ci, name, variables, p => {
            eq(p.pipeline.id, gid('Ci::Pipeline', first));
            verify(p.pipeline);
        });
        const stageNames = p => eq(p.stages.nodes.map(s => s.name), ['build', 'test']);
        await pipeline('getPipelineSummary', { ...full, includeCommitInfo: true }, p => {
            stageNames(p);
            eq(p.commit.shortId, state.ci.sha.slice(0, 8));
            eq(p.detailedStatus.icon, 'status_success');
            time(p.finishedAt);
            for (const stage of p.stages.nodes) eq(stage.detailedStatus.icon, 'status_success');
        });
        await pipeline('getPipelineHeaderData', full, p => {
            eq([String(p.iid), p.status, p.totalJobs, p.complete], [vars.iid, 'SUCCESS', 2, true]);
            eq([p.commit.sha, p.commit.title], [state.ci.sha, 'Verify artifact across two stages']);
            eq(p.user.username, owner.username);
            eq(p.errorMessages.nodes, []);
            time(p.finishedAt);
        });
        const jobs = await rest(ci.api + '/pipelines/' + first + '/jobs');
        eq(jobs.map(j => j.name).sort(), ['consumer', 'producer']);
        const names = ['producer', 'consumer'];
        const jobId = name => gid('Ci::Build', positive(one(jobs, 'name', name).id));
        const checkJobs = (pipeline, verify) => {
            eq(pipeline.stages.nodes.length, 2);
            pipeline.stages.nodes.forEach((stage, i) => {
                const group = only(stage.groups.nodes);
                const job = only(group.jobs.nodes);
                eq([job.name, job.id], [names[i], jobId(names[i])]);
                verify(job, group);
            });
        };
        await pipeline('getPipelineNeeds', vars, p => checkJobs(p, job => {
            eq(job.schedulingType, 'stage');
            eq(job.needs.nodes, []);
        }));
        await pipeline('getPipelineDetails', vars, p => {
            stageNames(p);
            eq(String(p.iid), vars.iid);
            eq(p.usesNeeds, false);
            checkJobs(p, (job, group) => {
                eq([job.status.group, group.status.group, group.size], ['success', 'success', 1]);
                eq(job.status.icon, 'status_success');
            });
        });
        await pipeline('getPipelineCorpuses', vars, p => {
            eq(ids(p.jobs.nodes), names.map(jobId).sort());
            const producer = one(p.jobs.nodes, 'name', 'producer');
            const archive = one(producer.artifacts.nodes, 'fileType', 'ARCHIVE');
            ok(archive.id && archive.downloadPath.includes('/jobs/' + one(jobs, 'name', 'producer').id + '/'));
        });
        await read(ci, 'getJob', { fullPath: ci.path, id: jobId('producer') }, p => {
            eq([p.job.id, p.job.name, p.job.detailedStatus.icon], [jobId('producer'), 'producer', 'status_success']);
            time(p.job.createdAt);
            time(p.job.startedAt);
        });
    });

    await section('snippet', async () => {
        const snippets = await rest(git.api + '/snippets');
        const latest = Math.max(...snippets.filter(s => s.title === 'Example' && s.visibility === 'private').map(s => s.id));
        const id = gid('ProjectSnippet', positive(latest));
        await check('GetSnippetQuery', { projectId: git.id, ids: [id] }, 'snippets', result => {
            const snippet = only(result.nodes);
            eq([snippet.id, snippet.title, snippet.visibilityLevel], [id, 'Example', 'private']);
            eq([snippet.project.id, snippet.project.fullPath], [git.id, git.path]);
            eq([snippet.author.id, snippet.author.username], [uid('owner'), owner.username]);
            eq(snippet.userPermissions.updateSnippet, true);
            const blob = only(snippet.blobs.nodes);
            eq([blob.name, blob.path, blob.size], ['demo.txt', 'demo.txt', 7]);
        }, { snippets: { __typename: 'SnippetConnection', nodes: [] } });
    });

    const issueType = { id: gid('WorkItems::Type', 1), name: 'Issue', iconName: 'work-item-issue' };
    const taskType = { id: gid('WorkItems::Type', 5), name: 'Task' };
    const item = gid('WorkItem', positive(state.marker.id));
    const namespace = { fullPath: ui.path };
    const issue = { ...namespace, iid: String(positive(state.marker.iid)) };
    const rootId = id => match(id, /^gid:\/\/gitlab\/Namespaces::ProjectNamespace\/[1-9]\d*$/);
    function inNamespace(name, vars, verify) {
        return check(name, vars, 'namespace', ns => { rootId(ns.id); verify(ns); });
    }
    // The REST list is a client-only selection. Verify the remaining namespace fields.
    await inNamespace('getWorkItemsRest', namespace, ns =>
        eq(ns, { id: ns.id, fullPath: ui.path, name: ui.name }));
    await read(ui, 'testCaseConfidential', issue, p =>
        eq(p.issuable, { id: gid('Issue', state.marker.id), confidential: false }), 'namespace');
    const preferences = role => ({ id: uid(role), userPreferences: { workItemsDisplaySettings: {} },
        workItemPreferences: null, workItemPreferencesWithType: null });
    await check('getUserWorkItemsPreferences', { namespace: ui.path, workItemTypeId: issueType.id },
        'currentUser', user => eq(user, preferences('owner')), { currentUser: preferences('outsider') });
    function itemFields(w) {
        eq([w.id, w.iid, w.title, w.titleHtml, w.confidential, w.state],
            [item, issue.iid, state.origin, state.origin, false, 'OPEN']);
        eq(w.workItemType, issueType);
        time(w.createdAt);
    }
    function fullItem(w) {
        itemFields(w);
        eq(w.project.id, ui.id);
        eq(w.author.id, uid('owner'));
        eq(w.author.username, owner.username);
        eq(w.namespace.fullPath, ui.path);
        rootId(w.namespace.id);
        eq(w.reference, ui.path + '#' + issue.iid);
        eq(new URL(w.webUrl).pathname, '/' + ui.path + '/-/work_items/' + issue.iid);
        eq([w.userPermissions.createNote, w.userPermissions.updateWorkItem], [true, true]);
        eq(w.features.assignees.assignees.nodes, []);
        eq(w.features.labels.labels.nodes, []);
        eq(w.features.description.description, w.description);
        if (second) eq(w.description, 'Updated after transfer');
        else eq(w.description, null);
    }
    await inNamespace('workItemPopover', issue, ns => {
        itemFields(ns.workItem);
        eq(ns.workItem.fullReference, ui.path + '#' + issue.iid);
        eq(ns.workItem.features.assignees.assignees.nodes, []);
    });
    await inNamespace('namespaceWorkItem', issue, ns => {
        fullItem(ns.workItem);
        eq(ns.workItem.namespace.id, ns.id);
    });
    await check('workItemById', { id: item }, 'workItem', fullItem);
    await check('workItemTreeQuery', { id: item }, 'workItem', w => {
        rootId(w.namespace.id);
        eq([w.id, w.title, w.workItemType, w.userPermissions.updateWorkItem], [item, state.origin, issueType, true]);
        const tree = w.features.hierarchy;
        eq([tree.hasChildren, tree.hasParent, tree.parent], [false, false, null]);
        eq(tree.children, { count: 0, nodes: [], pageInfo: emptyPage });
        const totals = only(tree.rolledUpCountsByType);
        eq(totals.workItemType.id, taskType.id);
        eq(totals.countsByState, { opened: 0, all: 0, closed: 0 });
    });
    await inNamespace('workItemLinkedItemsSlim', issue, ns => {
        eq(ns.workItem.id, item);
        eq(ns.workItem.features.linkedItems, { blockedByCount: 0, blockingCount: 0, linkedItems: { nodes: [] } });
    });
    await inNamespace('workItemMetadata', namespace, ns => {
        eq(ns.name, ui.name);
        eq([ns.userPermissions.createWorkItem, ns.userPermissions.adminProject, ns.userPermissions.adminIssue],
            [true, true, true]);
        eq(ns.availableFeatures.hasEpicsFeature, false);
        match(ns.metadata.maxAttachmentSize, /^[1-9]\d* MiB$/);
    });
    for (const name of ['getAllowedParentTypes', 'namespaceWorkItemTypes',
        'workItemTypesConfiguration', 'getNamespaceWorkItemTypes']) {
        await inNamespace(name, namespace, ns => {
            const types = ns.workItemTypes.nodes;
            const current = one(types, 'id', issueType.id), task = one(types, 'id', taskType.id);
            eq([current.name, task.name], ['Issue', 'Task']);
            const hierarchy = row => one(row.widgetDefinitions, 'type', 'HIERARCHY');
            hierarchy(current);
            if (name !== 'getAllowedParentTypes') eq(current.iconName, issueType.iconName);
            if (name === 'namespaceWorkItemTypes' || name === 'getAllowedParentTypes') {
                eq(hierarchy(current).allowedParentTypes.nodes, []);
                eq(one(hierarchy(task).allowedParentTypes.nodes, 'id', issueType.id).name, 'Issue');
            }
            if (name === 'namespaceWorkItemTypes') {
                eq(ns.userPermissions.setNewWorkItemMetadata, true);
                eq(hierarchy(current).allowedChildTypes.nodes, [taskType]);
            }
            if (name === 'workItemTypesConfiguration') {
                eq([current.enabled, current.archived, current.canUserCreateItems], [true, false, true]);
                eq([current.isFilterableListView, current.isFilterableBoardView], [true, true]);
            }
        });
    }

    await section('board', async () => {
        const boards = await rest(ui.api + '/boards');
        const boardId = gid('Board', positive(one(boards, 'name', 'Delivery').id));
        const vars = { fullPath: ui.path, boardId, isProject: true };
        const lists = p => {
            eq(p.board.id, boardId);
            const rows = p.board.lists.nodes;
            eq(rows.map(l => l.listType), ['backlog', 'closed']);
            ok(rows[0].id && rows[1].id && rows[0].id !== rows[1].id);
            return rows;
        };
        await read(ui, 'BoardLists', vars, p => {
            eq(p.board.hideBacklogList, false);
            eq(lists(p).map(l => l.title), ['Open', 'Closed']);
        });
        const issues = await rest(ui.api + '/issues');
        eq(issues.map(i => i.title).sort(), [state.origin, state.ui.title].sort());
        await read(ui, 'BoardListsEE', { ...vars, first: 10 }, p => {
            const [open, closed] = lists(p);
            eq(open.issues.pageInfo.hasNextPage, false);
            eq(closed.issues.nodes, []);
            eq(ids(open.issues.nodes), issues.map(i => gid('Issue', positive(i.id))).sort());
            for (const row of open.issues.nodes) {
                const issue = one(issues, 'iid', Number(row.iid));
                eq([row.title, row.author.username, row.closedAt], [issue.title, owner.username, null]);
                eq(row.workItemType, issueType);
            }
        });
    });
    return results;
}

module.exports = { run };
async function main() {
    const { E7_BASE: base, CE_CHECKOUT: checkout, E7_CREDS: path, E8_GRAPHQL_MODULE } = process.env;
    match(base, /^https?:\/\/127\.0\.0\.1:[1-9]\d{0,4}$/);
    const gql = require(E8_GRAPHQL_MODULE || join(checkout, 'node_modules/graphql'));
    eq(gql.version, '16.11.0');
    const creds = JSON.parse(readFileSync(path));
    async function request(role, path, payload) {
        const reply = await fetch(base + path, {
            method: payload ? 'POST' : 'GET', redirect: 'manual', signal: AbortSignal.timeout(30000),
            headers: { 'PRIVATE-TOKEN': creds[role].token, 'Content-Type': 'application/json' },
            body: JSON.stringify(payload),
        });
        return { status: reply.status, body: await reply.json() };
    }
    const rows = await run(JSON.parse(readFileSync(0)), creds, gql, checkout, request);
    process.stdout.write(JSON.stringify(rows));
}
if (require.main === module) main().catch(error => {
    console.error('E8 project queries', error.name);
    process.exitCode = 1;
});
