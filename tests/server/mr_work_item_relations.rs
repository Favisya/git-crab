use super::{deploy_keys::api, paired::with_project, wait_for};
use serde_json::{Value, json};
use std::collections::HashSet;
use tempfile::NamedTempFile;

const SIDEBAR: &str = r#"
query mergeRequestRelatedWorkItems($id: MergeRequestID!) {
  mergeRequest(id: $id) {
    id iid title reference(full: true)
    userPermissions { adminMergeRequest }
    workItemRelations {
      nodes {
        id linkType fromMrDescription
        workItem { id iid title webPath webUrl namespace { id fullPath } }
      }
    }
  }
}
"#;

const FILTERS: &str = r#"
query($id: MergeRequestID!, $types: [MergeRequestWorkItemLinkType!], $after: String) {
  mergeRequest(id: $id) {
    workItemRelations(types: $types, first: 1, after: $after) {
      pageInfo { endCursor hasNextPage }
      nodes { id linkType workItem { iid } }
    }
  }
}
"#;

#[test]
#[ignore = "requires PostgreSQL, Git and curl or a disposable CE with two users"]
fn merge_request_work_items_filter_confidential_mentions_and_follow_edits() {
    with_project(
        json!({
            "visibility":"public", "default_branch":"main", "initialize_with_readme":true,
            "merge_requests_access_level":"enabled"
        }),
        exercise,
    );
}

fn exercise(base: &str, owner: &NamedTempFile, peer: &NamedTempFile, project: &Value) {
    let path = format!("/api/v4/projects/{}", project["id"]);
    let create = |suffix: &str, body| {
        api(
            base,
            &format!("{path}/{suffix}"),
            owner,
            "POST",
            Some(body),
            201,
        )
    };
    let issues = [
        "Closing",
        "Mention",
        "Confidential",
        "From commit",
        "Code sample",
    ]
    .map(|title| {
        create(
            "issues",
            json!({"title":title,"confidential":title=="Confidential"}),
        )
    });
    let [close, mention, hidden, commit, sample] =
        issues.each_ref().map(|issue| issue["iid"].to_string());
    create(
        "repository/commits",
        json!({"branch":"topic","start_branch":"main","commit_message":format!("Fixes #{commit}"),
        "actions":[{"action":"create","file_path":"README.txt","content":"Data"}]}),
    );
    let review = create(
        "merge_requests",
        json!({
            "title":format!("See #{mention}"), "source_branch":"topic","target_branch":"main",
            "description":format!("Closes #{close}\n\nSee #{close} and #{hidden}. Example `#{sample}`.")
        }),
    );
    let relations = |actor: &NamedTempFile, query: &str, mut variables: Value| {
        variables["id"] = json!(format!("gid://gitlab/MergeRequest/{}", review["id"]));
        let reply = api(
            base,
            "/api/graphql",
            actor,
            "POST",
            Some(json!({"query":query,"variables":variables})),
            200,
        );
        assert!(reply.get("errors").is_none(), "{reply}");
        reply["data"]["mergeRequest"]["workItemRelations"].clone()
    };
    let verify = |actor: &NamedTempFile, expected: &[(&str, &str)]| {
        // CE refreshes references asynchronously when a diff is generated.
        let nodes = wait_for(40, "the expected issue references", || {
            let result = relations(actor, SIDEBAR, json!({}));
            let nodes = result["nodes"].as_array().unwrap();
            let matches = nodes
                .iter()
                .map(|node| {
                    (
                        node["workItem"]["iid"].as_str().unwrap(),
                        node["linkType"].as_str().unwrap(),
                    )
                })
                .eq(expected.iter().copied());
            matches.then(|| nodes.clone())
        });
        let mut ids = HashSet::new();
        for node in &nodes {
            let id = node["id"].as_str().unwrap();
            assert!(id.starts_with("gid://gitlab/MergeRequestIssue/") && ids.insert(id));
            assert_eq!(node["fromMrDescription"], true);
            let item = &node["workItem"];
            let iid = item["iid"].as_str().unwrap();
            let issue = issues
                .iter()
                .find(|row| row["iid"].to_string() == iid)
                .unwrap();
            assert_eq!(item["id"], format!("gid://gitlab/WorkItem/{}", issue["id"]));
            assert_eq!(item["title"], issue["title"]);
            assert!(
                item["namespace"]["id"]
                    .as_str()
                    .unwrap()
                    .starts_with("gid://gitlab/Namespaces::ProjectNamespace/")
            );
            assert_eq!(
                item["namespace"]["fullPath"],
                project["path_with_namespace"]
            );
            let web = format!(
                "/{}/-/work_items/{iid}",
                project["path_with_namespace"].as_str().unwrap()
            );
            assert_eq!(item["webPath"], web);
            assert!(item["webUrl"].as_str().unwrap().ends_with(&web));
        }
        nodes
    };
    let expected: [(&str, &str); 4] = [
        (&hidden, "MENTIONED"),
        (&mention, "MENTIONED"),
        (&commit, "CLOSES"),
        (&close, "CLOSES"),
    ];
    let all = verify(owner, &expected);
    assert_eq!(verify(peer, &expected[1..]), all[1..]);
    let first = relations(owner, FILTERS, json!({"types":["CLOSES"]}));
    assert_eq!(first["nodes"][0]["id"], all[2]["id"]);
    assert_eq!(first["pageInfo"]["hasNextPage"], true);
    let second = relations(
        owner,
        FILTERS,
        json!({"types":["CLOSES"],"after":first["pageInfo"]["endCursor"]}),
    );
    assert_eq!(second["nodes"][0]["id"], all[3]["id"]);
    assert_eq!(second["pageInfo"]["hasNextPage"], false);
    assert_eq!(
        relations(owner, FILTERS, json!({"types":["RELATED"]}))["nodes"],
        json!([])
    );
    api(
        base,
        &format!("{path}/merge_requests/{}", review["iid"]),
        owner,
        "PUT",
        Some(json!({"title":"Revised","description":format!("Resolves #{mention}")})),
        200,
    );
    verify(owner, &[(&commit, "CLOSES"), (&mention, "CLOSES")]);
}
