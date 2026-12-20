//! Server-side reads from GitLab FOSS CE 19.6.2 (see docs/upstream.md and
//! docs/GitLab-LICENSE). Inline documents retain the original operation names,
//! arguments, aliases and selections with comments and whitespace removed.
use super::{PROJECT_QUERY, Probe};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

mod pinned;
mod review_details;
mod roots;

pub(crate) fn contract(operation: &str) -> (Option<&'static str>, &'static str) {
    if pinned::digest(operation).is_some() {
        let expected = match operation {
            "getDeployKeys" => {
                "private project ID and null project for outsider, deploy keys are client-only"
            }
            "getWorkItemsRest" => {
                "private namespace identity and null namespace for outsider, work item list is client-only"
            }
            "getUserWorkItemsPreferences" => {
                "own user defaults and permission errors for both outsider namespace preference fields"
            }
            _ => "pinned CE document, private fixture fields and exact outsider response",
        };
        return (None, expected);
    }
    let expected = "verified project data for member and explicit null project for outsider";
    roots::contract(operation).unwrap_or((
        (operation == PROJECT_QUERY).then_some("Query.project"),
        expected,
    ))
}

fn outsider_check(operation: &str) -> &'static str {
    if pinned::digest(operation).is_some() || roots::contract(operation).is_some() {
        "outsider_matched"
    } else {
        "outsider_null"
    }
}

const PROJECTS: [&str; 4] = ["git", "registry", "ci", "ui"];
// app/assets/javascripts/ci/constants.js and the two CE pipeline forms.
const CI_FORM_POLLING_INTERVAL: Duration = Duration::from_secs(3);
const CI_FORM_MAX_POLLING_TIME: Duration = Duration::from_secs(15);
const MAX_ATTEMPTS: u64 = CI_FORM_MAX_POLLING_TIME.as_secs() / CI_FORM_POLLING_INTERVAL.as_secs();

fn ci_form(operation: &str) -> bool {
    matches!(operation, "ciConfigVariables" | "ciPipelineCreationInputs")
}

pub(super) fn verified(operation: &str, result: &Value, role: &Value) -> bool {
    let pair = |v: &Value| {
        v["role"] == *role
            && v["status"] == 200
            && v["matched"] == true
            && v["outsider"] == 200
            && v[outsider_check(operation)] == true
    };
    if let Some(digest) = pinned::digest(operation) {
        pair(result) && result["document_sha256"] == digest
    } else if operation == PROJECT_QUERY {
        PROJECTS.iter().all(|&name| pair(&result["projects"][name]))
    } else if ci_form(operation) {
        pair(result) && matches!(result["attempts"].as_u64(), Some(1..=MAX_ATTEMPTS))
    } else {
        pair(result)
    }
}

#[cfg(test)]
pub(super) fn fixture(operation: &str, role: &Value) -> Value {
    let mut pair = json!({"role":role,"status":200,"matched":true,"outsider":200,(outsider_check(operation)):true});
    if let Some(digest) = pinned::digest(operation) {
        pair["document_sha256"] = json!(digest);
    }
    if ci_form(operation) {
        pair["attempts"] = json!(1);
    }
    if operation != PROJECT_QUERY {
        return pair;
    }
    let mut result = json!({});
    for project in PROJECTS {
        result["projects"][project] = pair.clone();
    }
    result
}

fn evidence(
    role: &str,
    field: &str,
    expected: Value,
    member: (u16, Value),
    outsider: (u16, Value),
) -> Value {
    // A missing root, GraphQL error, or extra data must never pass as an access denial.
    json!({"role":role,"status":member.0,"matched":member.1 == json!({"data":{(field):expected}}),
        "outsider":outsider.0,"outsider_null":outsider.1 == json!({"data":{(field):null}})})
}

fn poll_ci_form(
    operation: &str,
    role: &str,
    expected: Value,
    mut body: Value,
    mut send: impl FnMut(&str, &Value, Option<Instant>) -> (u16, Value),
    wait: impl Fn(Duration),
) -> Value {
    let pending = json!({"data":{"project":{"id":expected["id"], (operation):null}}});
    let deadline = Instant::now() + CI_FORM_MAX_POLLING_TIME;
    let mut attempts = 0;
    loop {
        let start = Instant::now();
        attempts += 1;
        let last = attempts == MAX_ATTEMPTS || start >= deadline - CI_FORM_POLLING_INTERVAL;
        body["variables"]["failOnCacheMiss"] = json!(last);
        let member = send(role, &body, Some(deadline));
        let outsider = send("outsider", &body, Some(deadline));
        let cold = member.0 == 200 && member.1 == pending;
        let mut row = evidence(role, "project", expected.clone(), member, outsider);
        row["attempts"] = json!(attempts);
        if Instant::now() >= deadline {
            row["matched"] = json!(false);
            return row;
        }
        // Never retry past an authorization failure, even on a cold cache.
        if last || !cold || row["outsider"] != 200 || row["outsider_null"] != true {
            return row;
        }
        wait(CI_FORM_POLLING_INTERVAL.saturating_sub(start.elapsed()));
    }
}

struct Project {
    key: &'static str,
    id: u64,
    path: String,
    url: String,
}

impl Project {
    fn check(&self, p: &mut Probe, role: &str, query: &str, variables: Value, mut expected: Value) {
        let name = query
            .lines()
            .find_map(|line| line.strip_prefix("query "))
            .and_then(|s| s.split_once('('))
            .unwrap()
            .0;
        let key = format!("GraphQL {name}");
        assert!(
            name == PROJECT_QUERY || p.results.get(&key).is_none(),
            "duplicate operation {name}"
        );
        if p.base.is_none() {
            p.results[key] = json!(role);
            return;
        }
        let field = if query
            .split_once("namespace:")
            .is_some_and(|(_, field)| field.trim_start().starts_with("project("))
        {
            "namespace"
        } else {
            "project"
        };
        expected["id"] = json!(format!("gid://gitlab/Project/{}", self.id));
        let body = json!({"operationName":name,"query":query,"variables":variables});
        let send = |actor: &str, data: &Value, deadline| {
            p.api(actor, "/api/graphql", Some(data), deadline)
                .unwrap_or_default()
        };
        let row = if ci_form(name) {
            poll_ci_form(name, role, expected, body, send, std::thread::sleep)
        } else {
            evidence(
                role,
                field,
                expected,
                send(role, &body, None),
                send("outsider", &body, None),
            )
        };
        if name == PROJECT_QUERY {
            p.results[key]["projects"][self.key] = row;
        } else {
            p.results[key] = row;
        }
    }
}

pub(super) fn run(p: &mut Probe) {
    let [git, registry, ci, ui] = PROJECTS.map(|key| {
        let id = p.id(key);
        let info = p.lookup("owner", &format!("/projects/{id}"));
        let path = info["path_with_namespace"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let url = info["web_url"].as_str().unwrap_or_default().to_owned();
        let project = Project { key, id, path, url };
        project.check(
            p,
            "owner",
            "query getPermissions($projectPath: ID!) {
                project(fullPath: $projectPath) { id __typename userPermissions {
                    __typename pushCode forkProject createMergeRequestIn
                } }
            }",
            json!({"projectPath":project.path}),
            json!({"__typename":"Project","userPermissions":{"__typename":"ProjectPermissions",
                "pushCode":true,"forkProject":true,"createMergeRequestIn":true}}),
        );
        project
    });
    git.check(
        p,
        "reporter",
        "query getProjectInfo($projectPath: ID!) {
            project(fullPath: $projectPath) { id userPermissions {
                pushCode downloadCode createMergeRequestIn forkProject
            } repository { rootRef } }
        }",
        json!({"projectPath":git.path}),
        json!({"userPermissions":{"pushCode":false,"downloadCode":true,"createMergeRequestIn":true,
            "forkProject":true},"repository":{"rootRef":"main"}}),
    );
    registry.check(
        p,
        "reporter",
        "query getProjectRootRef($projectFullPath: ID!) {
            project(fullPath: $projectFullPath) { id repository { rootRef } }
        }",
        json!({"projectFullPath":registry.path}),
        json!({"repository":{"rootRef":"main"}}),
    );
    branches(p, &git, &ci, &registry);
    pipeline(p, &ci);
    reviews(p, &git);
    environments(p, &git);
    planning(p, &ui);
    roots::run(p, &git, &ci, &ui);
    pinned::run(p);
}

fn branches(p: &mut Probe, git: &Project, ci: &Project, registry: &Project) {
    git.check(
        p,
        "reporter",
        "query getProject($projectPath: ID! $branchNamesLimit: Int! $branchNamesOffset: Int!
            $branchNamesSearchPattern: String!) {
            project(fullPath: $projectPath) { id repository {
                branchNames(limit: $branchNamesLimit offset: $branchNamesOffset
                    searchPattern: $branchNamesSearchPattern)
                rootRef
            } }
        }",
        json!({"projectPath":git.path,"branchNamesLimit":10,"branchNamesOffset":0,
            "branchNamesSearchPattern":"feature-02"}),
        json!({"repository":{"branchNames":["feature-02"],"rootRef":"main"}}),
    );
    git.check(p, "reporter",
        "query getBranchesOptions($limit: Int!, $offset: Int!, $fullPath: ID!, $searchPattern: String!) {
            project(fullPath: $fullPath) { id repository {
                branchNames(limit: $limit, offset: $offset, searchPattern: $searchPattern)
            } }
        }",
        json!({"limit":10,"offset":0,"fullPath":git.path,"searchPattern":"feature-02"}),
        json!({"repository":{"branchNames":["feature-02"]}}));
    ci.check(p, "owner",
        "query getAvailableBranches($limit: Int! $offset: Int! $projectFullPath: ID! $searchPattern: String!) {
            project(fullPath: $projectFullPath) { id repository {
                branchNames(limit: $limit, offset: $offset, searchPattern: $searchPattern)
            } }
        }",
        json!({"limit":10,"offset":0,"projectFullPath":ci.path,"searchPattern":"main"}),
        json!({"repository":{"branchNames":["main"]}}));
    registry.check(
        p,
        "reporter",
        "query getBranches($projectPath: ID!, $searchPattern: String!) {
            project(fullPath: $projectPath) { id repository {
                branchNames(searchPattern: $searchPattern, limit: 100, offset: 0)
            } }
        }",
        json!({"projectPath":registry.path,"searchPattern":"main"}),
        json!({"repository":{"branchNames":["main"]}}),
    );
    git.check(
        p,
        "developer",
        "query getCommitListBranchNames($projectPath: ID!, $ref: String!) {
            project(fullPath: $projectPath) { id repository {
                branchNames(searchPattern: $ref, offset: 0, limit: 1)
            } }
        }",
        json!({"projectPath":git.path,"ref":"feature-01"}),
        json!({"repository":{"branchNames":["feature-01"]}}),
    );
    let sha = p.state["git"]["main"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    git.check(p, "developer",
        include_str!("../../../frontend/vendor/gitlab/projects/commits/graphql/queries/commit_details.query.graphql"),
        json!({"projectPath":git.path,"ref":"main"}),
        json!({"repository":{"commit":{"id":format!("gid://gitlab/Commit/{sha}"),
            "descriptionHtml":""}}}));
    git.check(
        p,
        "reporter",
        "query commitPopover($projectPath: ID!, $sha: String!) {
            project(fullPath: $projectPath) { id repository { commit(ref: $sha) {
                id title shortId authoredDate authorName author { id name avatarUrl } webPath
            } } }
        }",
        json!({"projectPath":git.path,"sha":sha}),
        json!({"repository":{"commit":{"id":format!("gid://gitlab/Commit/{sha}"),
            "title":"Commit 63","shortId":sha.get(..8).unwrap_or_default(),
            "authoredDate":"2026-01-01T00:00:00+00:00","authorName":"Benchmark","author":null,
            "webPath":format!("/{}/-/commit/{sha}",git.path)}}}),
    );
}

fn pipeline(p: &mut Probe, ci: &Project) {
    let yaml = super::git::config(&p.state);
    let file = ".gitlab-ci.yml";
    let meta = p.lookup(
        "owner",
        &format!("/projects/{}/repository/files/{file}?ref=main", ci.id),
    );
    let blob = format!(
        "gid://gitlab/Blob/{}",
        meta["blob_id"].as_str().unwrap_or_default()
    );
    ci.check(p, "owner",
        "query getPermalinkPath($fullPath: ID!, $path: String!, $ref: String!) {
            project(fullPath: $fullPath) { id repository { paginatedTree(path: $path, ref: $ref) {
                nodes { __typename permalinkPath }
            } } }
        }",
        json!({"fullPath":ci.path,"path":"","ref":"main"}),
        json!({"repository":{"paginatedTree":{"nodes":[{"__typename":"Tree",
            "permalinkPath":format!("/{}/-/tree/{}/",ci.path,p.state["ci"]["sha"].as_str().unwrap_or_default())}]}}}));
    ci.check(p, "owner",
        "query getBlobEdit($projectPath: ID!, $filePath: String!, $ref: String!, $refType: RefType) {
            project(fullPath: $projectPath) { id repository {
                blobs(paths: [$filePath], ref: $ref, refType: $refType) {
                    nodes { id canModifyBlob editBlobPath }
                }
            } }
        }",
        json!({"projectPath":ci.path,"filePath":file,"ref":"main","refType":"HEADS"}),
        json!({"repository":{"blobs":{"nodes":[{"id":blob,"canModifyBlob":true,
            "editBlobPath":format!("/{}/-/edit/main/{file}?ref_type=heads",ci.path)}]}}}));
    ci.check(p, "owner",
        "query GetFileMetadata($fullPath: ID!, $filePath: String!, $ref: String) {
            project(fullPath: $fullPath) { id repository { blobs(paths: [$filePath], ref: $ref) { nodes { id } } } }
        }",
        json!({"fullPath":ci.path,"filePath":file,"ref":"main"}),
        json!({"repository":{"blobs":{"nodes":[{"id":blob}]}}}));
    ci.check(p, "owner",
        "query getRepositoryFile($projectPath: ID! $ref: String! $filePaths: [String!]! $refType: RefType) {
            project(fullPath: $projectPath) { id repository {
                blobs(ref: $ref, paths: $filePaths, refType: $refType) {
                    nodes { id path size rawSize rawTextBlob storedExternally externalStorage }
                }
            } }
        }",
        json!({"projectPath":ci.path,"filePaths":[file],"ref":"main","refType":"HEADS"}),
        json!({"repository":{"blobs":{"nodes":[{"id":blob,"path":file,
            "size":yaml.len().to_string(),"rawSize":yaml.len().to_string(),"rawTextBlob":yaml,
            "storedExternally":null,"externalStorage":null}]}}}));
    ci.check(p, "owner",
        include_str!("../../../frontend/vendor/gitlab/ci/common/pipeline_inputs/graphql/queries/pipeline_creation_inputs.query.graphql"),
        json!({"fullPath":ci.path,"ref":"main"}), json!({"ciPipelineCreationInputs":[]}));
    ci.check(p, "owner",
        include_str!("../../../frontend/vendor/gitlab/ci/pipeline_new/graphql/queries/ci_config_variables.graphql"),
        json!({"fullPath":ci.path,"ref":"main"}), json!({"ciConfigVariables":[]}));

    // Each batch creates 22 pipelines. Resolve its first local IID against the
    // global ID recorded by the runner, then follow its producer job via REST.
    let iid = if p.state["events"] == 88 { "23" } else { "1" };
    let first = p.state["pipelines"]["first"].as_u64().unwrap_or_default();
    ci.check(
        p,
        "owner",
        "fragment PipelinePermissions on Pipeline { id userPermissions { updatePipeline } }
query getPipelinePermissions($projectPath: ID!, $iid: ID!) {
            project(fullPath: $projectPath) { id pipeline(iid: $iid) {
                ...PipelinePermissions downstream { nodes { ...PipelinePermissions } }
                upstream { ...PipelinePermissions }
            } }
        }",
        json!({"projectPath":ci.path,"iid":iid}),
        json!({"pipeline":{"id":format!("gid://gitlab/Ci::Pipeline/{first}"),
            "userPermissions":{"updatePipeline":true},"downstream":{"nodes":[]},"upstream":null}}),
    );
    let jobs = p.lookup(
        "owner",
        &format!("/projects/{}/pipelines/{first}/jobs", ci.id),
    );
    // Job IDs follow creation order, which can differ between the two engines.
    let mut tasks = ["producer", "consumer"].map(|name| (record_id(&jobs, "name", name), name));
    tasks.sort_unstable_by_key(|&(id, _)| std::cmp::Reverse(id));
    let nodes = tasks.map(|(id,name)| json!({
        "id":format!("gid://gitlab/Ci::Build/{id}"),"name":name,"scheduled":false,"scheduledAt":null,
        "detailedStatus":{"id":format!("success-{id}-{id}"),"action":{"id":format!("Ci::BuildPresenter-success-{id}"),
            "confirmationMessage":null,"icon":"retry","path":format!("/{}/-/jobs/{id}/retry",ci.path),"title":"Run again"},
            "detailsPath":format!("/{}/-/jobs/{id}",ci.path),"group":"success","hasDetails":true,
            "icon":"status_success","name":"SUCCESS","tooltip":"passed"}
    }));
    ci.check(p, "owner",
        "query getDownstreamPipelineJobs($fullPath: ID!, $iid: ID!, $retried: Boolean) {
            project(fullPath: $fullPath) { id pipeline(iid: $iid) {
                id jobs(retried: $retried) { nodes {
                    id detailedStatus { id action { id confirmationMessage icon path title }
                        detailsPath group hasDetails icon name tooltip }
                    name scheduled scheduledAt
                } }
            } }
        }",
        json!({"fullPath":ci.path,"iid":iid,"retried":false}),
        json!({"pipeline":{"id":format!("gid://gitlab/Ci::Pipeline/{first}"),"jobs":{"nodes":nodes}}}));
    let job = format!(
        "gid://gitlab/Ci::Build/{}",
        record_id(&jobs, "name", "producer")
    );
    ci.check(p, "owner",
        "query getJobInputs($fullPath: ID!, $id: JobID!) {
            project(fullPath: $fullPath) { id job(id: $id) {
                id inputs { name value } inputsSpec { name type description required default options regex }
            } }
        }",
        json!({"fullPath":ci.path,"id":job}),
        json!({"job":{"id":job,"inputs":[],"inputsSpec":[]}}));
}

fn record_id(rows: &Value, field: &str, value: &str) -> u64 {
    rows.as_array()
        .and_then(|list| list.iter().find(|row| row[field] == value))
        .and_then(|row| row["id"].as_u64())
        .unwrap_or_default()
}

fn reviews(p: &mut Probe, git: &Project) {
    // Re-read the first review after the exchange even when round B created another one.
    let row = p.lookup(
        "developer",
        &format!("/projects/{}/merge_requests/1", git.id),
    );
    let id = format!(
        "gid://gitlab/MergeRequest/{}",
        row["id"].as_u64().unwrap_or_default()
    );
    let by_path = json!({"projectPath":git.path,"iid":"1"});
    git.check(p, "developer",
        include_str!("../../../frontend/vendor/gitlab/ci/pipeline_new/graphql/queries/related_merge_request.query.graphql"),
        json!({"fullPath":git.path,"iid":"1"}),
        json!({"mergeRequest":{"id":id,"sourceBranch":"feature-01","webPath":format!("/{}/-/merge_requests/1",git.path)}}));
    git.check(p, "reporter",
        "query getMergeRequestState($projectPath: ID!, $iid: String!) {
            namespace: project(fullPath: $projectPath) { id issuable: mergeRequest(iid: $iid) { id state } }
        }",
        by_path.clone(), json!({"issuable":{"id":id,"state":"opened"}}));
    git.check(p, "reporter",
        "query mergeRequestReference($fullPath: ID!, $iid: String!) {
            namespace: project(fullPath: $fullPath) { id issuable: mergeRequest(iid: $iid) { id reference(full: true) } }
        }",
        json!({"fullPath":git.path,"iid":"1"}),
        json!({"issuable":{"id":id,"reference":format!("{}!1",git.path)}}));
    git.check(
        p,
        "developer",
        "query autoMergeFailedQuery($projectPath: ID!, $iid: String!) {
            project(fullPath: $projectPath) { id mergeRequest(iid: $iid) { id mergeError } }
        }",
        by_path.clone(),
        json!({"mergeRequest":{"id":id,"mergeError":null}}),
    );
    git.check(
        p,
        "developer",
        "query missingBranchQuery($projectPath: ID!, $iid: String!) {
            project(fullPath: $projectPath) { id mergeRequest(iid: $iid) { id sourceBranchExists } }
        }",
        by_path.clone(),
        json!({"mergeRequest":{"id":id,"sourceBranchExists":true}}),
    );
    git.check(p, "reporter",
        "query userPermissionsQuery($projectPath: ID!, $iid: String!) {
            project(fullPath: $projectPath) { id mergeRequest(iid: $iid) { id userPermissions { canMerge pushToSourceBranch } } }
        }",
        by_path.clone(),json!({"mergeRequest":{"id":id,"userPermissions":{"canMerge":false,"pushToSourceBranch":false}}}));
    git.check(p, "reporter",
        "query getReadyToMergeStatus($projectPath: ID!, $iid: String!) {
            project(fullPath: $projectPath) { id mergeRequest(iid: $iid) { id userPermissions { canMerge } } }
        }",
        by_path,json!({"mergeRequest":{"id":id,"userPermissions":{"canMerge":false}}}));
    review_details::run(p, git, &id);
    roots::reviews(p, git, &id);
}

fn environments(p: &mut Probe, git: &Project) {
    let list = p.lookup("reporter", &format!("/projects/{}/environments", git.id));
    let name = if p.state["events"] == 88 {
        "staging-b"
    } else {
        "staging"
    };
    let id = record_id(&list, "name", name);
    let gid = format!("gid://gitlab/Environment/{id}");
    // The original environment must remain available alongside staging-b.
    let original = format!(
        "gid://gitlab/Environment/{}",
        record_id(&list, "name", "staging")
    );
    git.check(p, "reporter",
        r#"query getEnvironmentDetails($projectFullPath: ID! $environmentName: String $first: Int
            $last: Int $after: String $before: String $orderBy: DeploymentsOrderByInput
            $statuses: [DeploymentStatus!]) {
            project(fullPath: $projectFullPath) { id name fullPath environment(name: $environmentName) {
                ...ProtectedEnvironment name tier lastDeployment(status: SUCCESS) { id job { id name } }
                deployments(statuses: $statuses orderBy: $orderBy first: $first last: $last
                    after: $after before: $before) {
                    pageInfo { startCursor endCursor hasNextPage hasPreviousPage }
                    nodes { id iid status ref tag webPath job {
                        ...DeploymentJob retryPath deploymentPipeline: pipeline {
                            id path ... on Pipeline { jobs(whenExecuted: ["manual"], retried: false) {
                                nodes { ...DeploymentJob scheduledAt }
                            } }
                        }
                        downstreamPipeline { id path }
                    }
                    commit { id shortId message webUrl authorGravatar authorName authorEmail author { ...User } }
                    triggerer { ...User } createdAt finishedAt }
                }
            } }
        }
        fragment DeploymentJob on CiJob { name id webPath playable }
        fragment ProtectedEnvironment on Environment { id }
        fragment User on User { id avatarUrl name username webUrl webPath }"#,
        json!({"projectFullPath":git.path,"environmentName":"staging","first":5,"orderBy":{"createdAt":"DESC"}}),
        json!({"name":git.path.rsplit('/').next(),"fullPath":git.path,"environment":{
            "id":original,"name":"staging","tier":"STAGING","lastDeployment":null,
            "deployments":{"pageInfo":{"startCursor":null,"endCursor":null,
                "hasNextPage":false,"hasPreviousPage":false},"nodes":[]}}}));
    let vars = json!({"projectFullPath":git.path,"environmentName":name});
    git.check(p, "reporter",
        "query getEnvironment($projectFullPath: ID!, $environmentName: String) {
            project(fullPath: $projectFullPath) { id environment(name: $environmentName) {
                id name description externalUrl kubernetesNamespace fluxResourcePath clusterAgent { id name }
            } }
        }",
        vars.clone(),
        json!({"environment":{"id":gid,"name":name,"description":null,"externalUrl":null,
            "kubernetesNamespace":null,"fluxResourcePath":null,"clusterAgent":null}}));
    git.check(
        p,
        "reporter",
        "query getEnvironmentFreezes($projectFullPath: ID!, $environmentName: String) {
            project(fullPath: $projectFullPath) { id environment(name: $environmentName) {
                id deployFreezes { startTime endTime }
            } }
        }",
        vars.clone(),
        json!({"environment":{"id":gid,"deployFreezes":[]}}),
    );
    git.check(p, "reporter",
        "query getEnvironmentClusterAgent($projectFullPath: ID!, $environmentName: String) {
            project(fullPath: $projectFullPath) { id environment(name: $environmentName) {
                id deploymentsDisplayCount fluxResourcePath kubernetesNamespace
                clusterAgent { id name webPath project { id fullPath } tokens { nodes { id lastUsedAt } } }
            } }
        }",
        vars,json!({"environment":{"id":gid,"deploymentsDisplayCount":"0",
            "fluxResourcePath":null,"kubernetesNamespace":null,"clusterAgent":null}}));
    git.check(p, "owner",
        "query getUserAuthorizedAgents($projectFullPath: ID!) {
            project(fullPath: $projectFullPath) { id userAccessAuthorizedAgents { nodes { agent { id name } } } }
        }",
        json!({"projectFullPath":git.path}), json!({"userAccessAuthorizedAgents":{"nodes":[]}}));
    git.check(p, "reporter",
        "query getProjectEnvironments($fullPath: ID!, $first: Int, $search: String) {
            project(fullPath: $fullPath) { id environments(first: $first, search: $search) { nodes { id name } } }
        }",
        json!({"fullPath":git.path,"first":10,"search":name}),
        json!({"environments":{"nodes":[{"id":gid,"name":name}]}}));
    git.check(p, "reporter",
        "query fetchEnvironment($fullPath: ID!, $name: String!) {
            project(fullPath: $fullPath) { id environment(name: $name) { id name path externalUrl } }
        }",
        json!({"fullPath":git.path,"name":name}),
        json!({"environment":{"id":gid,"name":name,"path":format!("/{}/-/environments/{id}",git.path),"externalUrl":null}}));
}

fn planning(p: &mut Probe, ui: &Project) {
    let marker = &p.state["marker"];
    let gid = format!("gid://gitlab/Issue/{}", marker["id"]);
    let reference = format!("{}#{}", ui.path, marker["iid"]);
    let vars = json!({"fullPath":ui.path,"iid":marker["iid"].to_string()});
    ui.check(p, "owner",
        "query workspacePermissions($fullPath: ID!) {
            namespace: project(fullPath: $fullPath) { id userPermissions { createDesign updateDesign moveDesign } }
        }",
        json!({"fullPath":ui.path}),
        json!({"userPermissions":{"createDesign":true,"updateDesign":true,"moveDesign":true}}));
    ui.check(
        p,
        "owner",
        "query issueLabels($fullPath: ID!, $iid: String) {
            namespace: project(fullPath: $fullPath) { id issuable: issue(iid: $iid) {
                id labels { nodes { ...Label } }
            } }
        }
        fragment Label on Label { id title description color textColor }",
        vars.clone(),
        json!({"issuable":{"id":gid,"labels":{"nodes":[]}}}),
    );
    ui.check(
        p,
        "owner",
        "query projectIssueMilestone($fullPath: ID!, $iid: String!) {
            namespace: project(fullPath: $fullPath) { id issuable: issue(iid: $iid) {
                id attribute: milestone { ...MilestoneFragment }
            } }
        }
        fragment MilestoneFragment on Milestone { id title webUrl: webPath dueDate expired }",
        vars.clone(),
        json!({"issuable":{"id":gid,"attribute":null}}),
    );
    ui.check(p, "owner",
        "query issueConfidential($fullPath: ID!, $iid: String) {
            namespace: project(fullPath: $fullPath) { id issuable: issue(iid: $iid) { id confidential } }
        }",
        vars.clone(),json!({"issuable":{"id":gid,"confidential":false}}));
    ui.check(
        p,
        "owner",
        "query issueDueDate($fullPath: ID!, $iid: String) {
            namespace: project(fullPath: $fullPath) { id issuable: issue(iid: $iid) { id dueDate } }
        }",
        vars.clone(),
        json!({"issuable":{"id":gid,"dueDate":null}}),
    );
    ui.check(p, "owner",
        "query issueReference($fullPath: ID!, $iid: String) {
            namespace: project(fullPath: $fullPath) { id issuable: issue(iid: $iid) { id reference(full: true) } }
        }",
        vars,json!({"issuable":{"id":gid,"reference":reference}}));
    let list = p.lookup("owner", &format!("/projects/{}/boards", ui.id));
    let mut names = vec!["Delivery"];
    if p.state["events"] == 88 {
        names.push("Delivery-b");
    }
    let boards: Vec<_> = names.into_iter().map(|name| json!({"id":format!("gid://gitlab/Board/{}",record_id(&list,"name",name)),"name":name})).collect();
    ui.check(p, "owner",
        "query ProjectBoard($fullPath: ID!, $boardId: BoardID!) {
            namespace: project(fullPath: $fullPath) { id board(id: $boardId) { ...BoardScopeFragment } }
        }
        fragment BoardScopeFragment on Board { id name hideBacklogList hideClosedList }",
        json!({"fullPath":ui.path,"boardId":boards[0]["id"]}),
        json!({"board":{"id":boards[0]["id"],"name":"Delivery","hideBacklogList":false,"hideClosedList":false}}));
    ui.check(
        p,
        "owner",
        "query project_boards($fullPath: ID!) {
            project(fullPath: $fullPath) { id boards { nodes { id name } } }
        }",
        json!({"fullPath":ui.path}),
        json!({"boards":{"nodes":boards}}),
    );
}

#[test]
fn denial_is_an_explicit_null_for_the_requested_root() {
    let member = json!({"id":"gid://gitlab/Project/5"});
    let ok = (200, json!({"data":{"namespace":member}}));
    for denied in [
        json!({"data":{}}),
        json!({"data":{"project":null}}),
        json!({"data":{"namespace":null},"errors":[{"message":"unknown field"}]}),
        json!({"data":{"namespace":null,"other":member}}),
        json!({"data":{"namespace":member}}),
    ] {
        let row = evidence(
            "owner",
            "namespace",
            member.clone(),
            ok.clone(),
            (200, denied),
        );
        assert!(!verified("issueReference", &row, &json!("owner")));
    }
    let denied = (200, json!({"data":{"namespace":null}}));
    let row = evidence("owner", "namespace", member, ok, denied);
    assert!(verified("issueReference", &row, &json!("owner")));
}

#[test]
fn approvals_must_match_both_the_imported_and_the_new_review() {
    let first =
        json!({"id":"gid://gitlab/MergeRequest/17","approved":false,"approvedBy":{"nodes":[]}});
    let second =
        json!({"id":"gid://gitlab/MergeRequest/21","approved":false,"approvedBy":{"nodes":[]}});
    let project =
        |nodes: Value| json!({"id":"gid://gitlab/Project/9","mergeRequests":{"nodes":nodes}});
    let expected = project(json!([first, second]));
    let passed = |nodes| {
        let row = evidence(
            "reporter",
            "namespace",
            expected.clone(),
            (200, json!({"data":{"namespace":project(nodes)}})),
            (200, json!({"data":{"namespace":null}})),
        );
        verified("getProjectMergeRequestsApprovals", &row, &json!("reporter"))
    };
    assert!(passed(json!([first, second])));
    assert!(!passed(json!([second])));
    assert!(!passed(json!([first, first])));
    let mut changed = first.clone();
    changed["approvedBy"]["nodes"] = json!([{"id":"gid://gitlab/User/2"}]);
    assert!(!passed(json!([changed, second])));
}

#[test]
fn all_four_projects_must_be_verified() {
    let role = json!("owner");
    let mut result = fixture(PROJECT_QUERY, &role);
    assert!(verified(PROJECT_QUERY, &result, &role));
    result["projects"]["registry"]["matched"] = json!(false);
    assert!(!verified(PROJECT_QUERY, &result, &role));
}

#[test]
fn ci_form_polls_both_roles_until_ready_and_requires_a_real_hit() {
    let owner = json!("owner");
    for name in ["ciConfigVariables", "ciPipelineCreationInputs"] {
        let expected = json!({"id":"gid://gitlab/Project/5",(name):[]});
        for ready_at in [1, 2, 5, 6] {
            let mut calls = 0usize;
            let mut deadline = None;
            let row = poll_ci_form(
                name,
                "owner",
                expected.clone(),
                json!({"variables":{}}),
                |role, request, until| {
                    let round = calls / 2 + 1;
                    assert_eq!(role, ["owner", "outsider"][calls % 2]);
                    assert_eq!(request["variables"]["failOnCacheMiss"], round == 5);
                    assert_eq!(*deadline.get_or_insert(until.unwrap()), until.unwrap());
                    calls += 1;
                    let project = if role == "outsider" {
                        Value::Null
                    } else if round == ready_at {
                        expected.clone()
                    } else {
                        json!({"id":expected["id"], (name):null})
                    };
                    (200, json!({"data":{"project":project}}))
                },
                |_| {},
            );
            assert_eq!(calls, ready_at.min(5) * 2);
            assert_eq!(row["attempts"], ready_at.min(5));
            assert_eq!(verified(name, &row, &owner), ready_at <= 5);
        }
    }
}

#[test]
fn ci_form_rejects_errors_wrong_projects_and_unauthorized_reads_without_retry() {
    let name = "ciConfigVariables";
    let expected = json!({"id":"gid://gitlab/Project/5",(name):[]});
    let pending = json!({"data":{"project":{"id":expected["id"],(name):null}}});
    let denied = json!({"data":{"project":null}});
    for (member, outsider) in [
        ((503, pending.clone()), (200, denied.clone())),
        (
            (200, json!({"data":{"project":{"id":expected["id"]}}})),
            (200, denied.clone()),
        ),
        (
            (
                200,
                json!({"data":{"project":{"id":"gid://gitlab/Project/6",(name):null}}}),
            ),
            (200, denied.clone()),
        ),
        (
            (
                200,
                json!({"data":pending["data"],"errors":[{"message":"invalid"}]}),
            ),
            (200, denied.clone()),
        ),
        ((200, denied.clone()), (200, denied.clone())),
        ((200, pending.clone()), (403, denied)),
        ((200, pending.clone()), (200, pending)),
    ] {
        let row = poll_ci_form(
            name,
            "owner",
            expected.clone(),
            json!({"variables":{}}),
            |role, _, _| {
                if role == "owner" {
                    member.clone()
                } else {
                    outsider.clone()
                }
            },
            |_| panic!("unexpected retry"),
        );
        assert_eq!(row["attempts"], 1);
        assert!(!verified(name, &row, &json!("owner")));
    }
}
