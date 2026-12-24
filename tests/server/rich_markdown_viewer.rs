use super::{Postgres, checked, request, serve};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::io::Write;

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn private_rich_markdown_respects_code_access_and_ref_type() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let postgres = Postgres::start(root);
    let account = |username| {
        let bytes = checked(postgres.forge().args(["create-user", username]));
        let token = std::str::from_utf8(&bytes).unwrap().trim();
        let credential = STANDARD.encode(format!("{username}:{token}"));
        let mut headers = tempfile::NamedTempFile::new_in(root).unwrap();
        writeln!(headers, "Authorization: Basic {credential}").unwrap();
        let argument = format!("@{}", headers.path().display());
        (headers, argument)
    };
    let (_owner_headers, owner) = account("owner");
    let (_visitor_headers, visitor) = account("visitor");
    let (_app, base) = serve(postgres.forge(), root);
    let api = |actor: &str, method: &str, path: &str, data: Option<Value>, expected| {
        let mut options = vec!["-H", actor, "-X", method];
        let payload = data.map(|data| data.to_string());
        if let Some(payload) = payload.as_deref() {
            options.extend(["--json", payload]);
        }
        let (status, body) = request(&base, &format!("/api/v4{path}"), &options);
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
        "/projects",
        Some(json!({
            "name":"rich-markdown", "visibility":"private", "default_branch":"main",
            "initialize_with_readme":false,
        })),
        201,
    );
    let scope = format!("/projects/{}", project["id"]);
    let path = project["path_with_namespace"].as_str().unwrap();
    let source = "# Synthetic heading\n\n\
                  [guide](./guide.md) [unsafe](JaVaScRiPt&colon;alert%281%29)\n\n\
                  <script>synthetic()</script>\n\n\
                  Inline <img src=x onerror=synthetic()> HTML\n";
    api(
        &owner,
        "POST",
        &format!("{scope}/repository/files/README.md"),
        Some(json!({"branch":"main", "commit_message":"Add viewer fixture", "content":source})),
        201,
    );
    let view = |actor: &str, ref_type: &str| {
        request(
            &base,
            &format!("/{path}/-/blob/main/README.md?format=json&viewer=rich&ref_type={ref_type}"),
            &["-H", actor],
        )
    };
    let (status, body) = view(&owner, "heads");
    assert_eq!(status, 200, "{body}");
    let rendered: Value = serde_json::from_str(&body).unwrap();
    let html = rendered["html"].as_str().unwrap();
    assert!(
        html.starts_with(r#"<div class="file-content js-markup-content md">"#),
        "{html}"
    );
    assert!(
        html.contains(r##"<h1 id="user-content-synthetic-heading"><a class="anchor""##),
        "missing heading permalink"
    );
    assert!(html.contains("<a href=\"./guide.md\">guide</a>"), "{html}");
    assert!(
        html.contains("&lt;script&gt;") && html.contains("&lt;img"),
        "{html}"
    );
    assert!(
        !html.contains("<script") && !html.contains("<img"),
        "{html}"
    );
    assert_eq!(html.matches("href=").count(), 2, "{html}");

    let id = api(
        &owner,
        "GET",
        &format!("{scope}/repository/branches/main"),
        None,
        200,
    );
    let commit = id["commit"]["id"].as_str().unwrap();
    let log_url = format!("/{path}/-/refs/main/logs_tree/?format=json&ref_type=HEADS");
    let request_logs = |actor: &str| request(&base, &log_url, &["-H", actor]);
    let (status, logs) = request_logs(&owner);
    assert_eq!(status, 200, "{logs}");
    let rows: Value = serde_json::from_str(&logs).unwrap();
    assert_eq!(rows[0]["file_name"], "README.md");
    assert_eq!(rows[0]["commit"]["id"], commit);
    assert_eq!(rows[0]["commit_path"], format!("/{path}/-/commit/{commit}"));
    assert_eq!(rows[0]["commit_title_html"], "Add viewer fixture");
    assert_eq!(request_logs(&visitor).0, 404);

    let plain_url = format!("/{path}/-/blob/main/README.md?format=json&viewer=simple");
    let (status, plain) = request(&base, &plain_url, &["-H", &owner]);
    assert_eq!(status, 200);
    let plain: Value = serde_json::from_str(&plain).unwrap();
    let source_html = plain["html"].as_str().unwrap();
    assert!(source_html.contains("id=\"LC1\""));
    assert!(source_html.contains("&lt;script&gt;synthetic()&lt;/script&gt;"));
    assert_eq!(request(&base, &plain_url, &["-H", &visitor]).0, 404);

    let graph = |actor: &str, body: Value| {
        let payload = body.to_string();
        let (status, body) = request(&base, "/api/graphql", &["-H", actor, "--json", &payload]);
        assert_eq!(status, 200, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let dismiss = json!({"query": "mutation { userCalloutCreate(input: {featureName: \"inline_blame_popover\"}) { errors userCallout { dismissedAt featureName } } }"});
    let saved = graph(&owner, dismiss.clone());
    let dismissed = &saved["data"]["userCalloutCreate"]["userCallout"];
    assert_eq!(dismissed["featureName"], "INLINE_BLAME_POPOVER", "{saved}");
    assert!(dismissed["dismissedAt"].as_str().is_some());
    assert_eq!(graph(&owner, dismiss), saved);
    let callouts =
        json!({"query": "{ currentUser { callouts { nodes { dismissedAt featureName } } } }"});
    assert_eq!(
        graph(&owner, callouts.clone())["data"]["currentUser"]["callouts"]["nodes"][0],
        *dismissed
    );
    assert_eq!(
        graph(&visitor, callouts)["data"]["currentUser"]["callouts"]["nodes"],
        json!([])
    );

    let hidden = |actor, ref_type| {
        let (status, body) = view(actor, ref_type);
        assert_eq!(status, 404, "{body}");
        assert!(!body.contains("Synthetic heading"));
    };
    hidden(&owner, "tags");
    hidden(&visitor, "heads");

    let id = api(&visitor, "GET", "/user", None, 200)["id"].clone();
    let members = format!("{scope}/members");
    api(
        &owner,
        "POST",
        &members,
        Some(json!({"user_id":id, "access_level":20})),
        201,
    );
    let (status, body) = view(&visitor, "heads");
    assert_eq!(status, 200, "{body}");
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), rendered);
    assert_eq!(request_logs(&visitor), (200, logs));

    api(&owner, "DELETE", &format!("{members}/{id}"), None, 204);
    hidden(&visitor, "heads");
    assert_eq!(request_logs(&visitor).0, 404);
}
