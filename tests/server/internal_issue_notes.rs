use super::{Postgres, checked, request, serve};
use serde_json::{Value, json};
use std::fs;

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn internal_issue_notes_are_visible_only_with_current_project_access() {
    let root = tempfile::Builder::new()
        .prefix("forge-issue-notes-")
        .tempdir()
        .unwrap();
    let postgres = Postgres::start(root.path());
    let authorization = |user: &str| {
        let token =
            String::from_utf8(checked(postgres.forge().args(["create-user", user]))).unwrap();
        let file = root.path().join(user);
        fs::write(&file, format!("Authorization: Bearer {}\n", token.trim())).unwrap();
        format!("@{}", file.display())
    };
    let owner = authorization("owner");
    let reporter = authorization("reporter");
    let (_app, base) = serve(postgres.forge(), root.path());
    let send = |auth: &str, method: &str, path: &str, payload: Option<Value>| {
        let mut options = vec!["--request", method];
        if !auth.is_empty() {
            options.extend(["--header", auth]);
        }
        let body = payload.map(|value| value.to_string());
        if let Some(body) = &body {
            options.extend(["--json", body]);
        }
        request(&base, path, &options)
    };
    let get = |auth: &str, path: &str| {
        let (status, body) = send(auth, "GET", path, None);
        assert_eq!(status, 200, "{path}: {body}");
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let post = |auth: &str, path: &str, body: Value| {
        let (status, body) = send(auth, "POST", path, Some(body));
        assert_eq!(status, 201, "{path}: {body}");
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let project = post(
        &owner,
        "/api/v4/projects",
        json!({"name":"notes","visibility":"public","initialize_with_readme":true}),
    );
    let scope = format!("/api/v4/projects/{}", project["id"]);
    let reporter_id = get(&reporter, "/api/v4/user")["id"].as_i64().unwrap();
    post(
        &owner,
        &format!("{scope}/members"),
        json!({"user_id":reporter_id,"access_level":20}),
    );
    let issue = post(
        &owner,
        &format!("{scope}/issues"),
        json!({"title":"Public work item"}),
    );
    let issue = format!("{scope}/issues/{}", issue["iid"]);
    let before_type = get(&owner, &issue);
    assert_eq!(
        send(
            &owner,
            "PUT",
            &issue,
            Some(json!({"issue_type":"incident"}))
        )
        .0,
        200
    );
    let incident = get(&owner, &issue);
    assert_eq!(incident["id"], before_type["id"]);
    assert_eq!(incident["iid"], before_type["iid"]);
    assert_eq!(incident["issue_type"], "incident");
    assert_eq!(
        send(&owner, "PUT", &issue, Some(json!({"issue_type":"task"}))).0,
        400
    );
    let asset = root.path().join("internal.txt");
    fs::write(&asset, "Synthetic internal attachment\n").unwrap();
    let multipart = format!("file=@{}", asset.display());
    let (status, body) = request(
        &base,
        &format!("{issue}/uploads"),
        &["--header", &reporter, "--form", &multipart],
    );
    assert_eq!(status, 201, "{body}");
    let file: Value = serde_json::from_str(&body).unwrap();
    let download = file["full_path"].as_str().unwrap();
    assert_eq!(
        send(&reporter, "GET", download, None),
        (200, "Synthetic internal attachment\n".into())
    );
    assert_eq!(send("", "GET", download, None).0, 404);
    let notes = format!("{issue}/notes");
    let activity = format!("{issue}/activity");
    let related = format!("{issue}/related_merge_requests");
    let ordinary = post(&owner, &notes, json!({"body":"Ordinary fixture"}));
    assert_eq!(ordinary["internal"], false);
    let ordinary = format!("{notes}/{}", ordinary["id"]);

    post(
        &owner,
        &format!("{scope}/repository/files/change"),
        json!({"branch":"topic","start_branch":"main","content":"change","commit_message":"Start a review"}),
    );
    let mr = post(
        &owner,
        &format!("{scope}/merge_requests"),
        json!({"title":"Independent review","source_branch":"topic","target_branch":"main"}),
    );
    let internal = post(
        &reporter,
        &notes,
        json!({"body":format!("Internal fixture !{}",mr["iid"]),"internal":true}),
    );
    assert_eq!(internal["internal"], true);
    assert_eq!(internal["confidential"], true);
    let internal = format!("{notes}/{}", internal["id"]);
    assert_eq!(get(&owner, &internal)["internal"], true);
    assert_eq!(get(&reporter, &notes).as_array().unwrap().len(), 2);
    assert_eq!(get(&reporter, &activity).as_array().unwrap().len(), 2);
    assert_eq!(get(&reporter, &issue)["user_notes_count"], 2);
    assert_eq!(get("", &activity).as_array().unwrap().len(), 1);
    assert_eq!(get("", &issue)["user_notes_count"], 1);
    assert_eq!(send("", "GET", &internal, None).0, 401);
    assert_eq!(get(&owner, &related), json!([]));
    assert_eq!(get(&reporter, &related), json!([]));

    assert_eq!(
        send(
            &reporter,
            "PUT",
            &ordinary,
            Some(json!({"body":"Foreign edit"})),
        )
        .0,
        403
    );
    assert_eq!(
        send(
            &reporter,
            "PUT",
            &internal,
            Some(json!({"body":"Confidentiality stays fixed","internal":false})),
        )
        .0,
        400
    );
    assert_eq!(
        send(
            &owner,
            "PUT",
            &internal,
            Some(json!({"body":"Owner may moderate a member's note"})),
        )
        .0,
        200
    );
    assert_eq!(get(&reporter, &internal)["internal"], true);
    assert_eq!(
        get(&reporter, "/api/dashboard/projects?tab=contributed")["total"],
        1
    );
    assert!(
        get(&reporter, "/api/dashboard/activity?filter=your_activity")
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["action"] == "commented on issue")
    );

    let member = format!("{scope}/members/{reporter_id}");
    assert_eq!(send(&owner, "DELETE", &member, None).0, 204);
    assert_eq!(send(&reporter, "GET", download, None).0, 404);
    assert_eq!(send(&owner, "GET", download, None).0, 200);
    assert_eq!(send(&reporter, "GET", &internal, None).0, 404);
    assert_eq!(
        send(
            &reporter,
            "POST",
            &notes,
            Some(json!({"body":"An internal request stays unpublished","internal":true})),
        )
        .0,
        403
    );
    let visible = get(&reporter, &activity);
    assert_eq!(visible.as_array().unwrap().len(), 1);
    assert_eq!(visible[0]["body"], "Ordinary fixture");
    assert_eq!(get(&reporter, &issue)["user_notes_count"], 1);
    assert_eq!(
        get(&reporter, "/api/dashboard/projects?tab=contributed")["total"],
        0
    );
    assert_eq!(
        get(&reporter, "/api/dashboard/activity?filter=your_activity"),
        json!([])
    );
    assert_eq!(get(&owner, &issue)["user_notes_count"], 2);
    assert_eq!(send(&owner, "DELETE", &internal, None).0, 204);
    assert_eq!(get(&owner, &issue)["user_notes_count"], 1);
    let public = post(
        &reporter,
        &notes,
        json!({"body":"Signed public reader comment"}),
    );
    assert_eq!(public["internal"], false);
    assert_eq!(get("", &activity).as_array().unwrap().len(), 2);
}
