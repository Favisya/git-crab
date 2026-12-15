use super::{Postgres, checked, request, serve};
use serde_json::{Value, json};
use std::fs;

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn issue_discussions_keep_reply_order_and_current_visibility() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let postgres = Postgres::start(root);
    let authorization = |name: &str| {
        let token =
            String::from_utf8(checked(postgres.forge().args(["create-user", name]))).unwrap();
        let path = root.join(name);
        fs::write(&path, format!("Authorization: Bearer {}\n", token.trim())).unwrap();
        format!("@{}", path.display())
    };
    let owner = authorization("owner");
    let reporter = authorization("reporter");
    let outsider = authorization("outsider");
    let (_app, base) = serve(postgres.forge(), root);
    let api = |auth: &str, method: &str, path: &str, data: Option<Value>, expected| -> Value {
        let mut options = vec!["--request", method];
        if !auth.is_empty() {
            options.extend(["--header", auth]);
        }
        let json = data.map(|value| value.to_string());
        if let Some(body) = &json {
            options.extend(["--json", body]);
        }
        let (status, body) = request(&base, path, &options);
        assert_eq!(status, expected, "{method} {path}: {body}");
        if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&body).unwrap()
        }
    };
    let project = api(
        &owner,
        "POST",
        "/api/v4/projects",
        Some(json!({"name":"discussion","visibility":"private","initialize_with_readme":true})),
        201,
    );
    let project_id = project["id"].as_i64().unwrap();
    let project = format!("/api/v4/projects/{project_id}");
    let reporter_id = api(&reporter, "GET", "/api/v4/user", None, 200)["id"].clone();
    api(
        &owner,
        "POST",
        &format!("{project}/members"),
        Some(json!({"user_id": reporter_id, "access_level": 20})),
        201,
    );
    let issue = |title: &str| {
        let created = api(
            &owner,
            "POST",
            &format!("{project}/issues"),
            Some(json!({"title":title})),
            201,
        );
        format!("{project}/issues/{}", created["iid"])
    };
    let issue_url = issue("Discussion fixture");
    let other_issue = issue("Other issue");
    let notes = format!("{issue_url}/notes");
    let discussions = format!("{issue_url}/discussions");
    // The v4 client distinguishes parameter errors, model validation and hidden resources.
    let issues = format!("{project}/issues");
    assert_eq!(
        api(&outsider, "GET", &issue_url, None, 404),
        json!({"message":"404 Project Not Found"})
    );
    assert_eq!(
        api(&owner, "GET", &format!("{issues}/999"), None, 404),
        json!({"message":"404 Not found"})
    );
    assert_eq!(
        api("", "GET", &notes, None, 401),
        json!({"message":"401 Unauthorized"})
    );
    assert_eq!(
        api(&owner, "POST", &issues, Some(json!({})), 400),
        json!({"error":"title is missing"})
    );
    assert_eq!(
        api(
            &owner,
            "PUT",
            &issue_url,
            Some(json!({"title":null,"state_event":"close"})),
            400
        ),
        json!({"message":{"title":["can't be blank"]}})
    );
    assert_eq!(api(&owner, "GET", &issue_url, None, 200)["state"], "opened");
    let title = "Я".repeat(255);
    let (status, body) = request(
        &base,
        &other_issue,
        &[
            "-H",
            &owner,
            "-X",
            "PUT",
            "--data-urlencode",
            &format!("title={title}"),
        ],
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["title"],
        title
    );
    assert_eq!(
        api(&owner, "POST", &notes, Some(json!({})), 400),
        json!({"error":"body is missing"})
    );
    let ordinary = api(
        &owner,
        "POST",
        &notes,
        Some(json!({"body":"Ordinary root"})),
        201,
    );
    let note_url = format!("{notes}/{}", ordinary["id"]);
    assert_eq!(
        api(&owner, "PUT", &note_url, Some(json!({"body":""})), 400),
        json!({"error":"body is empty"})
    );
    assert_eq!(
        api(&owner, "PUT", &note_url, Some(json!({})), 200),
        ordinary
    );
    api(
        &owner,
        "POST",
        &notes,
        Some(json!({"body":"Internal root","internal":true})),
        201,
    );
    let first_page = api(
        &reporter,
        "GET",
        &format!("{discussions}?per_page=1"),
        None,
        200,
    );
    let second_page = api(
        &reporter,
        "GET",
        &format!("{discussions}?per_page=1&page=2"),
        None,
        200,
    );
    assert_eq!(first_page[0]["individual_note"], true);
    assert_eq!(first_page[0]["notes"][0]["id"], ordinary["id"]);
    assert_eq!(second_page[0]["notes"][0]["internal"], true);
    let page = |after: &Value| {
        let query = r#"query($iid: String!, $after: String) {
            namespace(fullPath: "owner/discussion") {
                workItem(iid: $iid) {
                    userPermissions { adminParentLink moveWorkItem setWorkItemMetadata updateWorkItem deleteWorkItem }
                    features { notes { discussions(first: 1, after: $after, sort: CREATED_ASC) {
                        pageInfo { startCursor endCursor hasNextPage hasPreviousPage }
                        nodes { notes { nodes { body } } }
                    } } }
                }
            }
        }"#;
        let variables = json!({"iid":issue_url.rsplit('/').next().unwrap(),"after":after});
        let response = api(
            &reporter,
            "POST",
            "/api/graphql",
            Some(json!({"query":query,"variables":variables})),
            200,
        );
        assert!(response.get("errors").is_none(), "{response}");
        let item = &response["data"]["namespace"]["workItem"];
        assert_eq!(
            item["userPermissions"],
            json!({
                "adminParentLink":true,"moveWorkItem":true,"setWorkItemMetadata":true,
                "updateWorkItem":true,"deleteWorkItem":false
            })
        );
        item["features"]["notes"]["discussions"].clone()
    };
    let first = page(&Value::Null);
    assert_eq!(
        first["nodes"][0]["notes"]["nodes"][0]["body"],
        "Ordinary root"
    );
    assert!(first["pageInfo"]["startCursor"].is_null());
    assert_eq!(first["pageInfo"]["hasPreviousPage"], false);
    assert_eq!(first["pageInfo"]["hasNextPage"], true);
    let second = page(&first["pageInfo"]["endCursor"]);
    assert_eq!(
        second["nodes"][0]["notes"]["nodes"][0]["body"],
        "Internal root"
    );
    assert!(second["pageInfo"]["endCursor"].is_null());
    assert_eq!(second["pageInfo"]["hasNextPage"], false);
    assert_eq!(second["pageInfo"]["hasPreviousPage"], true);
    assert!(second["pageInfo"]["startCursor"].is_string());
    assert_eq!(page(&second["pageInfo"]["startCursor"]), first);
    let ordinary_discussion = first_page[0]["id"].as_str().unwrap();
    let internal_discussion = second_page[0]["id"].as_str().unwrap();
    let public_thread = format!("{discussions}/{ordinary_discussion}");
    let internal_thread = format!("{discussions}/{internal_discussion}");
    api("", "GET", &discussions, None, 401);
    api(&outsider, "GET", &discussions, None, 404);
    api(
        &reporter,
        "GET",
        &format!("{other_issue}/discussions/{ordinary_discussion}"),
        None,
        404,
    );
    std::thread::scope(|scope| {
        for body in ["First reply", "Second reply"] {
            let api = &api;
            let reporter = &reporter;
            let public_thread = &public_thread;
            scope.spawn(move || {
                let reply = api(
                    reporter,
                    "POST",
                    &format!("{public_thread}/notes"),
                    Some(json!({"body":body})),
                    201,
                );
                assert_eq!(reply["type"], "DiscussionNote");
                assert_eq!(reply["internal"], false);
            });
        }
    });
    let threaded = api(&owner, "GET", &public_thread, None, 200);
    assert_eq!(threaded["id"], ordinary_discussion);
    assert_eq!(threaded["individual_note"], false);
    assert_eq!(threaded["notes"][0]["id"], ordinary["id"]);
    assert_eq!(threaded["notes"][0]["type"], "DiscussionNote");
    assert_eq!(threaded["notes"].as_array().unwrap().len(), 3);
    let confidential_reply = api(
        &reporter,
        "POST",
        &format!("{internal_thread}/notes"),
        Some(json!({"body":"Confidential reply"})),
        201,
    );
    assert_eq!(confidential_reply["internal"], true);
    assert_eq!(confidential_reply["confidential"], true);
    let explicit = api(
        &reporter,
        "POST",
        &discussions,
        Some(json!({"body":"Explicit thread"})),
        201,
    );
    assert_eq!(explicit["individual_note"], false);
    assert_eq!(explicit["notes"][0]["body"], "Explicit thread");

    let file = root.join("fixture.md");
    fs::write(&file, "Editor attachment").unwrap();
    let multipart = format!("file=@{}", file.display());
    let upload = || {
        request(
            &base,
            "/owner/discussion/uploads",
            &["--header", &reporter, "--form", &multipart],
        )
    };
    let (status, body) = upload();
    assert_eq!(status, 200, "{body}");
    let uploaded: Value = serde_json::from_str(&body).unwrap();
    let url = uploaded["link"]["url"].as_str().unwrap();
    assert!(url.starts_with("/uploads/") && url.ends_with("/fixture.md"));
    let markdown = format!("[fixture.md]({url})");
    assert_eq!(
        uploaded,
        json!({"link":{"alt":"fixture.md","url":url,"markdown":markdown}})
    );
    let download = format!("/-/project/{project_id}{url}");
    assert_eq!(
        request(&base, &download, &["--header", &reporter]),
        (200, "Editor attachment".into())
    );

    // GitLab CE app/graphql/queries/mcp/notes/create_note.mutation.graphql.
    let other = api(&reporter, "GET", &other_issue, None, 200);
    let add_note = || {
        let query = "mutation createNote($input: CreateNoteInput!) {
            createNote(input: $input) {
                note { id body bodyHtml internal createdAt updatedAt url author { id name username } discussion { id } }
                errors
            }
        }";
        let input = json!({
            "noteableId":format!("gid://gitlab/WorkItem/{}", other["id"]),
            "body":markdown
        });
        api(
            &reporter,
            "POST",
            "/api/graphql",
            Some(json!({"query":query,"variables":{"input":input}})),
            200,
        )
    };
    let created = add_note();
    assert!(created.get("errors").is_none(), "{created}");
    let note = &created["data"]["createNote"]["note"];
    assert_eq!(note["body"], markdown);
    assert!(note["bodyHtml"].as_str().unwrap().contains(&download));
    assert_eq!(note["author"]["username"], "reporter");
    assert!(note["createdAt"].is_string() && note["updatedAt"].is_string());
    api(
        &owner,
        "DELETE",
        &format!("{project}/members/{reporter_id}"),
        None,
        204,
    );
    api(&reporter, "GET", &internal_thread, None, 404);
    assert_eq!(upload().0, 404);
    assert_eq!(request(&base, &download, &["--header", &reporter]).0, 404);
    let denied = add_note();
    assert_eq!(denied["data"], json!({"createNote":null}));
    assert_eq!(denied["errors"][0]["path"], json!(["createNote"]));
    assert_eq!(
        api(&owner, "GET", &other_issue, None, 200)["user_notes_count"],
        1
    );
    api(
        &owner,
        "PUT",
        &project,
        Some(json!({"visibility":"public"})),
        200,
    );
    api(
        &reporter,
        "POST",
        &format!("{internal_thread}/notes"),
        Some(json!({"body":"Revoked user reply"})),
        404,
    );
    api(&reporter, "GET", &internal_thread, None, 404);
    let visible = api(&reporter, "GET", &discussions, None, 200);
    assert_eq!(visible.as_array().unwrap().len(), 2);
    assert_eq!(visible[0]["id"], ordinary_discussion);
    assert_eq!(visible[1]["id"], explicit["id"]);
    let internal_notes = api(
        &owner,
        "GET",
        &format!("{internal_thread}/notes"),
        None,
        200,
    );
    assert_eq!(internal_notes.as_array().unwrap().len(), 2);
    assert_eq!(internal_notes[1]["id"], confidential_reply["id"]);
    api(
        &owner,
        "DELETE",
        &format!("{notes}/{}", ordinary["id"]),
        None,
        204,
    );
    let remaining = api(&owner, "GET", &public_thread, None, 200);
    assert_eq!(remaining["id"], ordinary_discussion);
    assert_eq!(remaining["notes"].as_array().unwrap().len(), 2);
}
