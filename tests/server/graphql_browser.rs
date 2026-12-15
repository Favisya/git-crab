use super::{deploy_keys::api, paired::with_project};
use serde_json::{Value, json};
use std::{
    env, fs,
    time::{Duration, SystemTime},
};
use tempfile::NamedTempFile;

#[test]
#[ignore = "requires PostgreSQL, Git and curl or a disposable CE with two users"]
fn browser_queries_on_private_project() {
    with_project(
        json!({
            "visibility":"private","default_branch":"main","initialize_with_readme":true
        }),
        |base, owner, _, project| exercise(base, owner, project),
    );
}

fn exercise(base: &str, owner: &NamedTempFile, project: &Value) {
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
    let issue = create("issues", json!({"title":"Fixture issue"}));
    assert_eq!(issue.get("description"), Some(&Value::Null));
    let detail = format!("{path}/issues/{}", issue["iid"]);
    for next in [json!(""), json!("content"), Value::Null] {
        let body = json!({"description":next});
        let saved = api(base, &detail, owner, "PUT", Some(body), 200);
        assert_eq!(saved.get("description"), Some(&next));
        assert_eq!(
            api(base, &detail, owner, "GET", None, 200).get("description"),
            Some(&next)
        );
    }
    create(
        "repository/commits",
        json!({"branch":"topic","start_branch":"main","commit_message":"Add a fixture",
        "actions":[{"action":"create","file_path":"example.txt","content":"Fixture\n"}]}),
    );
    let review = create(
        "merge_requests",
        json!({"title":"Fixture review","source_branch":"topic","target_branch":"main",
        "description":format!("Closes #{}",issue["iid"])}),
    );
    assert_eq!(issue["iid"], review["iid"]);
    let full_path = &project["path_with_namespace"];
    let week_ago =
        chrono::DateTime::<chrono::Utc>::from(SystemTime::now() - Duration::from_secs(7 * 86400));
    let by_file = |file| {
        let reply = api(
            base,
            "/api/graphql",
            owner,
            "POST",
            Some(json!({
                "query": "query($fullPath: ID!, $file: String!, $since: Time!) {
                    project(fullPath: $fullPath) {
                        mergeRequests(state: opened, targetBranches: [\"main\"],
                            blobPath: $file, createdAfter: $since) {
                            count nodes { id title sourceBranch }
                        }
                    }
                }",
                "variables":{"fullPath":full_path,"file":file,"since":week_ago.to_rfc3339()}
            })),
            200,
        );
        assert!(reply.get("errors").is_none(), "{reply}");
        reply["data"]["project"]["mergeRequests"].clone()
    };
    assert_eq!(
        by_file("example.txt"),
        json!({"count":1,"nodes":[{"id":format!("gid://gitlab/MergeRequest/{}",review["id"]),
            "title":"Fixture review","sourceBranch":"topic"}]})
    );
    assert_eq!(by_file("README.md"), json!({"count":0,"nodes":[]}));
    let values = json!({
        "fullPath":full_path,"projectFullPath":full_path,"projectPath":full_path,"namespace":full_path,
        "iid":issue["iid"].to_string(),"search":"","ref":"main","path":"","blobPath":"README.md",
        "filePath":"README.md","shouldFetchRawText":true,"pageSize":15,"targetBranch":"main",
        "createdAfter":week_ago.to_rfc3339(),"workItemTypeId":"gid://gitlab/WorkItems::Type/1"
    });
    let baseline: Value = serde_json::from_str(include_str!(
        "../../docs/quality/api-contracts-2026-12-12.json"
    ))
    .unwrap();
    let roots = baseline["browser_roots"].as_object().unwrap();
    // CI can exercise the same fixture without a second GitLab checkout. A
    // paired acceptance run provides all observed operations from that checkout.
    let operations: Vec<Value> = if let Some(source) = env::var_os("FORGE_TEST_GRAPHQL_OPERATIONS")
    {
        let docs: Vec<Value> = serde_json::from_slice(&fs::read(source).unwrap()).unwrap();
        assert_eq!(docs.len(), roots.len());
        docs
    } else {
        vec![
            json!({"name":"currentUser","variables":{},"query":"query currentUser { currentUser { ...User } } fragment User on User { id avatarUrl name username webUrl webPath }"}),
            json!({"name":"hasWorkItems","variables":{"fullPath":"ID!"},"query":"query hasWorkItems($fullPath: ID!, $workItemTypeIds: [WorkItemsTypeID!], $includeDescendants: Boolean = true) { namespace(fullPath: $fullPath) { id workItems(workItemTypeIds: $workItemTypeIds, includeDescendants: $includeDescendants) { count(limit: 1) } } }"}),
        ]
    };
    let mut seen = std::collections::BTreeSet::new();
    for op in &operations {
        let name = op["name"].as_str().unwrap();
        assert!(seen.insert(name) && roots.contains_key(name), "{name}");
        let mut variables = json!({});
        for (key, kind) in op["variables"].as_object().unwrap() {
            let kind = kind.as_str().unwrap();
            if key == "id" {
                variables[key] = match kind {
                    "MergeRequestID!" => {
                        json!(format!("gid://gitlab/MergeRequest/{}", review["id"]))
                    }
                    "WorkItemID!" => json!(format!("gid://gitlab/WorkItem/{}", issue["id"])),
                    _ => panic!("unexpected id type {kind}"),
                };
            } else if kind.ends_with('!')
                || matches!(key.as_str(), "path" | "targetBranch" | "pageSize")
            {
                let value = values
                    .get(key)
                    .unwrap_or_else(|| panic!("missing {name}.{key}"));
                variables[key] = if kind.starts_with('[') {
                    json!([value])
                } else {
                    value.clone()
                };
            }
        }
        let reply = api(
            base,
            "/api/graphql",
            owner,
            "POST",
            Some(json!({"query":op["query"],"variables":variables,"operationName":name})),
            200,
        );
        if name == "projectGenerateDescriptionPermissions"
            && env::var_os("FORGE_TEST_CE_URL").is_some()
        {
            let errors = reply["errors"].as_array().unwrap();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0]["message"], baseline["ce_missing_field"]);
            assert!(reply["data"].is_null());
            continue;
        }
        assert!(reply.get("errors").is_none(), "{name}: {}", reply["errors"]);
        let data = reply["data"].as_object().unwrap();
        assert!(
            !data.is_empty() && data.values().all(|field| !field.is_null()),
            "{name}"
        );
        let mut keys = data.keys().collect::<Vec<_>>();
        keys.sort();
        assert_eq!(json!(keys), roots[name], "{name}");
    }
    println!("Checked {} page queries", seen.len());
}
