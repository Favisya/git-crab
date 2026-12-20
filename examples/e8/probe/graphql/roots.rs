// Keep project, group and namespace IDs separate. CE and Forge may assign
// different local IDs to the project namespace, its work items and snippets.
use super::{Probe, Project};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod namespace;
mod projects;

pub(super) fn contract(name: &str) -> Option<(Option<&'static str>, &'static str)> {
    let (root, expected) = match name {
        "namespaceId" => (
            Some("Query.namespace"),
            "project namespace ID confirmed against the marker issue and full path, hidden from outsider",
        ),
        "namespacePaths"
        | "getWorkItemsCountOnly"
        | "getAsyncSuperSidebarData"
        | "namespaceMergeRequestsEnabled"
        | "createWorkItemFeatures"
        | "hasWorkItems"
        | "savedViews" => (
            None,
            "private namespace features, counts or saved views and null namespace for outsider",
        ),
        "workItemParticipants"
        | "workItemLinkedItems"
        | "workItemEmailParticipantsByIid"
        | "workItemCurrentUserTodos"
        | "openChildItemCount"
        | "workItemLinkedResources"
        | "workItemTimeTracking"
        | "projectWorkItemAwardEmojis" => (
            None,
            "marker issue and its selected widget fields, hidden namespace for outsider",
        ),
        "workItemNotesByIid" => (
            None,
            "the original title change by the owner, with no duplicate after retry and no outsider access",
        ),
        "getWorkItemNotificationsById" => (
            Some("Query.workItem"),
            "marker notifications and explicit workItem permission error for outsider",
        ),
        "workItemDevelopment"
        | "getWorkItemDesignList"
        | "getAllowedWorkItemChildTypes"
        | "getAllowedWorkItemParentTypes"
        | "workItemRelatedItem"
        | "boardInheritedParent" => (
            None,
            "marker details and explicit workItem permission error for outsider",
        ),
        "getUserGroupsAndProjects" => (
            Some("Query.user"),
            "matching private project and owner, no project or group details for outsider",
        ),
        "getUserPersonalAccessTokens" => (
            None,
            "no revoked owner tokens and token list hidden from outsider",
        ),
        "searchTodosGroups" => (
            None,
            "pending group in owner's memberships and no outsider matches",
        ),
        "getPipelineSchedulesQuery" => (
            None,
            "each actor's own identity and pipeline schedules only for project owner",
        ),
        "projectsAutocomplete" => (
            Some("Query.projects"),
            "matching private project and empty outsider search",
        ),
        "searchTodosProjects"
        | "searchUserProjectsWithIssuesEnabled"
        | "searchUserProjectsWithMergeRequestsEnabled"
        | "searchUserProjectsToMove"
        | "getProjects"
        | "jiraGetProjects"
        | "accessTokensGetProjects" => (None, "matching private project and empty outsider search"),
        "CurrentUserFrecentProjects" => (
            Some("Query.frecentProjects"),
            "owner's visited projects and no outsider visits",
        ),
        "currentUser" => (
            None,
            "each actor's own profile, paths and null avatar on accounts without uploads or Gravatar",
        ),
        "getAccessTokenPermissions" => (
            Some("Query.accessTokenPermissions"),
            "all 673 CE permission definitions and boundaries for both signed-in users",
        ),
        "getUser" => (
            Some("Query.currentUser"),
            "each actor's own user ID and empty callouts",
        ),
        "getUserGitpodInfo" => (
            None,
            "each actor's CurrentUser type, own ID and disabled Gitpod integration",
        ),
        "getApplicationInfo" => (
            Some("Query.gitpodEnabled"),
            "disabled Gitpod feature for both signed-in users",
        ),
        "SnippetBlobContent" => (
            Some("Query.snippets"),
            "private demo.txt contents for owner and empty collection for outsider",
        ),
        "group_boards" => (
            Some("Query.group"),
            "pending private group and its boards, hidden from outsider",
        ),
        "getCustomEmoji" => (
            None,
            "pending group with no custom emoji, hidden from outsider",
        ),
        "mergeRequestDiffStats" => (
            Some("Query.mergeRequest"),
            "first review's binary diff and null merge request for outsider",
        ),
        "mergeRequestStack" | "mrTimeTrackingReport" | "mergeRequestRelatedWorkItems" => (
            None,
            "first review's selected fields and explicit null merge request for outsider",
        ),
        _ => return None,
    };
    Some((root, expected))
}

pub(super) fn run(p: &mut Probe, git: &Project, ci: &Project, ui: &Project) {
    projects::run(p, git, ci, ui);
    namespace::run(p, ui);
    group(p, git);
    snippet(p, git);
}

const DENIED: &str = "The resource that you are attempting to access does not exist or you don't have permission to perform this action";

fn matches_outside(doc: &str, body: Value, expected: Value) -> bool {
    // A work item lookup reports the field that failed authorization.
    // Other operations filter private records or return the outsider's own data.
    let mut envelope = json!({"data":expected});
    if expected == json!({"workItem":null}) {
        let Some((line, column)) = doc
            .lines()
            .enumerate()
            .find_map(|(i, line)| line.find("workItem(").map(|pos| (i + 1, pos + 1)))
        else {
            return false;
        };
        envelope["errors"] = json!([{"message":DENIED,"path":["workItem"],"locations":[{"line":line,"column":column}]}]);
    }
    body == envelope
}

fn profile(p: &Probe, project: &Project, role: &str) -> Value {
    let username = p.creds[role]["username"].as_str().unwrap_or_default();
    let base = project.url.strip_suffix(&project.path).unwrap_or_default();
    json!({"id":format!("gid://gitlab/User/{}",p.creds[role]["id"]),"username":username,
        "name":username,"avatarUrl":null,"webPath":format!("/{username}"),
        "webUrl":format!("{base}{username}")})
}

fn page_info() -> Value {
    json!({"startCursor":null,"endCursor":null,"hasNextPage":false,"hasPreviousPage":false})
}

fn expected_response(name: &str, mut body: Value, expected: Value) -> bool {
    // One UI visit and one README visit in the same week have equal scores.
    // CE orders on score alone. Preserve the full rows and their multiplicity.
    if name == "CurrentUserFrecentProjects"
        && expected["frecentProjects"]
            .as_array()
            .is_some_and(|v| v.len() == 2)
    {
        let Some(rows) = body
            .pointer_mut("/data/frecentProjects")
            .and_then(Value::as_array_mut)
        else {
            return false;
        };
        rows.sort_by(|a, b| a["fullPath"].as_str().cmp(&b["fullPath"].as_str()));
    }
    if name == "workItemNotesByIid" && namespace::normalize_note(&mut body).is_none() {
        return false;
    }
    // A one-row search has the same nonempty opaque cursor at both ends.
    if matches!(
        name,
        "accessTokensGetProjects" | "getProjects" | "jiraGetProjects"
    ) {
        let page = &body["data"]["projects"]["pageInfo"];
        if !page["startCursor"].as_str().is_some_and(|s| !s.is_empty())
            || page["startCursor"] != page["endCursor"]
        {
            return false;
        }
        body["data"]["projects"]["pageInfo"]["startCursor"] = Value::Null;
        body["data"]["projects"]["pageInfo"]["endCursor"] = Value::Null;
    }
    !expected.is_null() && body == json!({"data":expected})
}

// CE 19.6.2 returns the same permissions for either authenticated actor.
// Keep the full envelope for exact comparison. Only replace the large array
// with its count and SHA-256 over compact JSON sorted by name and object key.
fn permission_digest(mut body: Value) -> Value {
    let Some(rows) = body
        .pointer_mut("/data/accessTokenPermissions")
        .and_then(Value::as_array_mut)
    else {
        return Value::Null;
    };
    rows.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    for row in rows.iter_mut() {
        row.sort_all_objects();
    }
    let digest = Sha256::digest(serde_json::to_vec(rows).unwrap());
    body["data"]["accessTokenPermissions"] =
        json!({"entries":rows.len(),"sha256":format!("{digest:x}")});
    body
}

fn check(p: &mut Probe, doc: &str, variables: &Value, owner: Value, outsider: Value) {
    let name = doc
        .strip_prefix("query ")
        .unwrap()
        .split(['(', ' ', '\n'])
        .next()
        .unwrap();
    let key = format!("GraphQL {name}");
    let role = "owner";
    assert!(contract(name).is_some(), "undefined operation {name}");
    assert!(p.results.get(&key).is_none(), "duplicate operation {name}");
    if p.base.is_none() {
        p.results[key] = json!(role);
        return;
    }
    let body = json!({"operationName":name,"query":doc,"variables":variables});
    let send = |role| {
        let (status, response) = p
            .api(role, "/api/graphql", Some(&body), None)
            .unwrap_or_default();
        (
            status,
            if name == "getAccessTokenPermissions" {
                permission_digest(response)
            } else {
                response
            },
        )
    };
    let (status, response) = send(role);
    let (denied, other) = send("outsider");
    let matched = expected_response(name, response, owner);
    let outsider_matched = matches_outside(doc, other, outsider);
    p.results[key] = json!({"role":role,"status":status,"matched":matched,"outsider":denied,"outsider_matched":outsider_matched});
}

pub(super) fn reviews(p: &mut Probe, git: &Project, id: &str) {
    projects::project_views(p, git, id);
    let v = json!({"id":id});
    let hidden = json!({"mergeRequest":null});
    check(p, "query mergeRequestDiffStats($id: MergeRequestID!) { mergeRequest(id: $id) { id diffStatsSummary {
        fileCount additions deletions } } }",&v,
          json!({"mergeRequest":{"id":id,"diffStatsSummary":{"fileCount":1,"additions":0,"deletions":0}}}),hidden.clone());
    check(p, "query mergeRequestStack($id: MergeRequestID!) { mergeRequest(id: $id) { id stack { id text: title href:
        webPath createdAt diffStatsSummary { fileCount additions deletions } } } }",&v,json!({"mergeRequest":{"id":id,"stack":[]}}),hidden.clone());
    check(p, "query mergeRequestRelatedWorkItems($id: MergeRequestID!) { mergeRequest(id: $id) { id iid title
        reference(full: true) userPermissions { adminMergeRequest } workItemRelations { nodes { id linkType
        fromMrDescription workItem { id iid title webPath webUrl namespace { id fullPath } } } } } }",&v,
          json!({"mergeRequest":{"id":id,"iid":"1","title":"Review","reference":format!("{}!1",git.path),"userPermissions":{"adminMergeRequest":true},"workItemRelations":{"nodes":[]}}}),hidden);
    check(
        p,
        r#"query mrTimeTrackingReport($id: MergeRequestID!) { issuable: mergeRequest(id: $id) { id title timelogs
        { nodes { ...TimelogFragment } } } } fragment TimelogFragment on Timelog { __typename id timeSpent user
        { id name } spentAt note { id body } summary userPermissions { deleteTimelog @gl_introduced(version:
        "19.6.0") } }"#,
        &v,
        json!({"issuable":{"id":id,"title":"Review","timelogs":{"nodes":[]}}}),
        json!({"issuable":null}),
    );
}

fn snippet(p: &mut Probe, git: &Project) {
    let snippets = p.lookup("owner", &format!("/projects/{}/snippets", git.id));
    let id = snippets
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["title"] == "Example" && s["visibility"] == "private")
        .filter_map(|s| s["id"].as_u64())
        .max()
        .unwrap_or_default();
    let gid = format!("gid://gitlab/ProjectSnippet/{id}");
    let v = json!({"ids":[gid],"rich":false,"paths":["demo.txt"],"projectId":format!("gid://gitlab/Project/{}",git.id)});
    let nodes = json!([{"__typename":"Snippet","id":gid,"blobs":{"__typename":"SnippetBlobConnection","hasUnretrievableBlobs":false,
        "nodes":[{"__typename":"SnippetBlob","path":"demo.txt","plainData":r#"<span id="LC1" class="line" data-lang="plaintext">example</span>"#}]}}]);
    check(p, "query SnippetBlobContent( $ids: [SnippetID!] $rich: Boolean! $paths: [String!] $projectId: ProjectID )
        { snippets(ids: $ids projectId: $projectId) { __typename nodes { __typename id blobs(paths: $paths) {
        __typename nodes { __typename path richData @include(if: $rich) plainData @skip(if: $rich) }
        hasUnretrievableBlobs } } } }",&v,
          if id>0 {json!({"snippets":{"__typename":"SnippetConnection","nodes":nodes}})} else {Value::Null},json!({"snippets":{"__typename":"SnippetConnection","nodes":[]}}));
}

fn group(p: &mut Probe, git: &Project) {
    let suffix = if p.state["events"] == 88 { "-b" } else { "" };
    let name = git
        .path
        .rsplit('/')
        .next()
        .unwrap()
        .strip_suffix("-git")
        .unwrap_or("");
    let name = format!("{name}-team{suffix}");
    let list = if name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
        p.lookup("owner", &format!("/groups?search={name}"))
    } else {
        Value::Null
    };
    let id = list
        .as_array()
        .and_then(|v| {
            v.iter().find_map(|g| {
                let id = g["id"].as_u64()?;
                (id > 0
                    && g["visibility"] == "private"
                    && g["full_path"] == format!("{name}-deletion_scheduled-{id}"))
                .then_some(id)
            })
        })
        .unwrap_or_default();
    let path = format!("{name}-deletion_scheduled-{id}");
    let gid = format!("gid://gitlab/Group/{id}");
    let memberships = |role: &str, nodes: Value| json!({"currentUser":{"id":format!("gid://gitlab/User/{}",p.creds[role]["id"]),"groups":{"nodes":nodes}}});
    check(p, "query searchTodosGroups($search: String) { currentUser { id groups(search: $search) { nodes { id name
        fullName } } } }", &json!({"search":name}),
        if id>0 {memberships("owner",json!([{"id":gid,"name":path,"fullName":path}]))} else {Value::Null},memberships("outsider",json!([])));
    let hidden = json!({"group":null});
    check(
        p,
        "query group_boards($fullPath: ID!) { group(fullPath: $fullPath) { id boards { nodes { id name } } } }",
        &json!({"fullPath":path}),
        if id > 0 {
            json!({"group":{"id":gid,"boards":{"nodes":[]}}})
        } else {
            Value::Null
        },
        hidden.clone(),
    );
    check(p, "query getCustomEmoji($groupPath: ID! $after: String) { group(fullPath: $groupPath) { id
        customEmoji(after: $after includeAncestorGroups: true) { pageInfo { hasNextPage endCursor } nodes { id
        name url } } } }",&json!({"groupPath":path}),
        if id>0 {json!({"group":{"id":gid,"customEmoji":{"nodes":[],"pageInfo":{"hasNextPage":false,"endCursor":null}}}})} else {Value::Null},hidden);
}

#[test]
fn work_item_permission_errors_must_identify_the_selected_field() {
    let doc = "query read($id: WorkItemID!) {\n  workItem(id: $id) { id } }";
    let expected = json!({"workItem":null});
    let valid = json!({"data":expected,"errors":[{"message":DENIED,"path":["workItem"],"locations":[{"line":2,"column":3}]}]});
    let matches = |v| matches_outside(doc, v, expected.clone());
    assert!(matches(valid.clone()));
    assert!(!matches(json!({"data":expected})));
    for (pointer, value) in [
        ("/errors/0/message", json!("Invalid input")),
        ("/errors/0/path/0", json!("project")),
        ("/errors/0/locations/0/line", json!(1)),
        ("/data/workItem", json!({"id":"private"})),
    ] {
        let mut wrong = valid.clone();
        *wrong.pointer_mut(pointer).unwrap() = value;
        assert!(!matches(wrong));
    }
}

#[test]
fn filtered_connections_and_per_actor_queries_do_not_accept_blanket_denials() {
    let name = "getUser";
    let role = json!("owner");
    let expected = json!({"currentUser":{"id":"gid://gitlab/User/4","callouts":{"nodes":[]}}});
    for body in [
        json!({"data":{"currentUser":null}}),
        json!({"data":{"currentUser":{"id":"gid://gitlab/User/1","callouts":{"nodes":[]}}}}),
        json!({"data":expected,"errors":[{"message":"denied"}]}),
    ] {
        assert!(!matches_outside("", body, expected.clone()));
    }
    let mut row = super::fixture(name, &role);
    assert!(super::verified(name, &row, &role));
    row["outsider_matched"] = Value::Null;
    row["outsider_null"] = json!(true);
    assert!(!super::verified(name, &row, &role));
    let empty = json!({"projects":{"nodes":[]}});
    assert!(!matches_outside(
        "",
        json!({"data":{"projects":{"nodes":[{"id":"private"}]}}}),
        empty
    ));
}

#[test]
fn single_project_search_validates_cursors_and_every_result_field() {
    let expected =
        json!({"projects":{"nodes":[{"id":"gid://gitlab/Project/1"}],"pageInfo":page_info()}});
    let matches = |v| expected_response("getProjects", v, expected.clone());
    let mut body = json!({"data":expected});
    assert!(!matches(body.clone()));
    let page = &mut body["data"]["projects"]["pageInfo"];
    page["startCursor"] = json!("opaque");
    page["endCursor"] = json!("opaque");
    assert!(matches(body.clone()));
    for (pointer, value) in [
        ("/data/projects/nodes/0/id", json!("gid://gitlab/Project/2")),
        ("/data/projects/pageInfo/startCursor", json!("other")),
        ("/data/projects/pageInfo/hasNextPage", json!(true)),
    ] {
        let mut wrong = body.clone();
        *wrong.pointer_mut(pointer).unwrap() = value;
        assert!(!matches(wrong));
    }
}

#[test]
fn equally_ranked_visits_accept_either_order_but_never_a_duplicate() {
    let matched = |rows: Value| {
        expected_response(
            "CurrentUserFrecentProjects",
            json!({"data":{"frecentProjects":rows}}),
            json!({"frecentProjects":[{"fullPath":"demo/ci"},{"fullPath":"demo/ui"}]}),
        )
    };
    assert!(matched(
        json!([{"fullPath":"demo/ui"},{"fullPath":"demo/ci"}])
    ));
    assert!(!matched(
        json!([{"fullPath":"demo/ui"},{"fullPath":"demo/ui"}])
    ));
    assert!(!matched(json!([{"fullPath":"demo/ui"}])));
}

#[test]
fn permission_catalog_preserves_fields_duplicates_and_envelope_errors() {
    let a = json!({"name":"read","boundaries":["PROJECT"]});
    let b = json!({"name":"create","boundaries":["GROUP"]});
    let digest = |rows: Value| permission_digest(json!({"data":{"accessTokenPermissions":rows}}));
    let expected = digest(json!([a, b]));
    assert_eq!(expected, digest(json!([b, a])));
    assert_eq!(expected["data"]["accessTokenPermissions"]["entries"], 2);
    assert_ne!(expected, digest(json!([a, a])));
    assert_ne!(expected, digest(json!([a, b, b])));
    assert_ne!(
        expected,
        digest(json!([a,{"name":"create","boundaries":["PROJECT"]}]))
    );
    assert_ne!(expected, permission_digest(expected.clone()));
    assert_ne!(
        expected,
        permission_digest(json!({"data":{"accessTokenPermissions":[a,b]},"errors":[]}))
    );
}
