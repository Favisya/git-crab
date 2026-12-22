use super::{Postgres, checked, header_value, request, request_bytes, request_with_headers, serve};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::io::Write;
use url::{Position, Url};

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
        html.contains(
            r##"<h1 id="user-content-synthetic-heading">Synthetic heading<a class="anchor""##
        ),
        "{html}"
    );
    assert!(
        html.contains(&format!(
            "<a href=\"/{path}/-/blob/main/guide.md?ref_type=heads\">guide</a>"
        )),
        "{html}"
    );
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

/// The `href` or `src` of the element that ends with `end`.
fn destination(html: &str, attribute: &str, end: &str) -> String {
    let before = &html[..html
        .find(end)
        .unwrap_or_else(|| panic!("no {end} in {html}"))];
    let start = before.rfind(&format!("{attribute}=\"")).unwrap() + attribute.len() + 2;
    let value = &before[start..];
    value[..value.find('"').unwrap_or(value.len())].replace("&amp;", "&")
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn signed_out_reader_follows_readme_links_from_every_repository_view() {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nsynthetic";
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let postgres = Postgres::start(root);
    let bytes = checked(postgres.forge().args(["create-user", "owner"]));
    let token = std::str::from_utf8(&bytes).unwrap().trim();
    let mut headers = tempfile::NamedTempFile::new_in(root).unwrap();
    writeln!(headers, "PRIVATE-TOKEN: {token}").unwrap();
    let owner = format!("@{}", headers.path().display());
    let (_app, base) = serve(postgres.forge(), root);
    let post = |path: &str, data: Value| {
        let (status, body) = request(
            &base,
            &format!("/api/v4{path}"),
            &["-H", &owner, "--json", &data.to_string()],
        );
        assert_eq!(status, 201, "{path}: {body}");
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let project = post(
        "/projects",
        json!({"name":"readme-links", "visibility":"public", "default_branch":"main",
               "initialize_with_readme":false}),
    );
    let scope = format!("/projects/{}", project["id"]);
    let path = project["path_with_namespace"].as_str().unwrap();
    let readme = "# Project\n\n[Install](#install) [Again](#install-1) [Translation](README.ru.md)\n\
                  [Guide](docs/guide.md#usage) [Folder](docs) [License](/LICENSE)\n\
                  [Above](../../../LICENSE) [Site](https://example.test/a) [Mail](mailto:a@example.test)\n\n\
                  ![Logo](docs/logo.png)\n\n## Install\n\n## Install\n";
    let commit = |branch: &str, start: Option<&str>, label: &str| {
        let action = |file: &str, content: &str| {
            json!({"action": if start.is_some() { "update" } else { "create" },
                   "file_path":file, "content":content})
        };
        let mut actions = vec![
            action("README.md", readme),
            action("README.ru.md", &format!("Translation on {label}\n")),
            action("LICENSE", &format!("License on {label}\n")),
            action(
                "docs/guide.md",
                &format!(
                    "# Usage\n\nGuide on {label}. [Home](../README.ru.md) ![Logo](logo.png)\n"
                ),
            ),
        ];
        if start.is_none() {
            actions.push(json!({"action":"create", "file_path":"docs/logo.png",
                                "encoding":"base64", "content":STANDARD.encode(PNG)}));
        }
        // An unchanged README would make an empty update.
        if start.is_some() {
            actions.remove(0);
        }
        let mut body =
            json!({"branch":branch, "commit_message":"Add documents", "actions":actions});
        if let Some(start) = start {
            body["start_branch"] = json!(start);
        }
        post(&format!("{scope}/repository/commits"), body);
    };
    commit("main", None, "main");
    commit("topic/docs", Some("main"), "topic");

    // The CE pages take the README address from this query and fetch it as JSON.
    let rendered = |reference: &str, file: &str| {
        let query = json!({
            "query": "query($path: ID!, $ref: String, $file: String!) {
                project(fullPath: $path) { repository {
                    blobs(paths: [$file], ref: $ref, refType: HEADS) { nodes { webPath } }
                } }
            }",
            "variables": {"path":path, "ref":reference, "file":file},
        });
        let (status, body) = request(&base, "/api/graphql", &["--json", &query.to_string()]);
        assert_eq!(status, 200, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        let node = &body["data"]["project"]["repository"]["blobs"]["nodes"][0];
        let web_path = node["webPath"].as_str().unwrap();
        let (status, body) = request(&base, &format!("{web_path}&format=json&viewer=rich"), &[]);
        assert_eq!(status, 200, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        body["html"].as_str().unwrap().to_owned()
    };
    let resolve = |page: &str, link: &str| {
        let url = Url::parse(&base).unwrap().join(page).unwrap();
        url.join(link).unwrap()
    };
    let read = |page: &str, link: &str, expected: &str| {
        let mut url = resolve(page, link);
        let (status, body) = request(&base, &url[Position::BeforePath..Position::AfterQuery], &[]);
        assert_eq!(status, 200, "{page} {link}: {body}");
        url.query_pairs_mut()
            .append_pair("format", "json")
            .append_pair("viewer", "simple");
        let (status, body) = request(&base, &url[Position::BeforePath..Position::AfterQuery], &[]);
        assert_eq!(status, 200, "{page} {link}: {body}");
        assert!(body.contains(expected), "{page} {link}: {body}");
    };
    let image = |page: &str, link: &str| {
        let url = resolve(page, link);
        let (status, bytes) = request_bytes(&base, &url[Position::BeforePath..], &[]);
        assert_eq!((status, bytes.as_slice()), (200, PNG), "{page} {link}");
    };

    for (reference, label, pages) in [
        (
            "main",
            "main",
            vec![
                format!("/{path}"),
                format!("/{path}/-/tree/main"),
                format!("/{path}/-/blob/main/README.md"),
            ],
        ),
        (
            "topic/docs",
            "topic",
            vec![
                format!("/{path}/-/tree/topic/docs"),
                format!("/{path}/-/blob/topic/docs/README.md?ref_type=heads"),
            ],
        ),
    ] {
        let html = rendered(reference, "README.md");
        let link = |text: &str| destination(&html, "href", &format!("\">{text}</a>"));
        for page in &pages {
            let (status, body) = request(&base, page, &[]);
            assert_eq!(status, 200, "{page}: {body}");
            read(
                page,
                &link("Translation"),
                &format!("Translation on {label}"),
            );
            read(page, &link("Guide"), &format!("Guide on {label}"));
            read(page, &link("License"), &format!("License on {label}"));
            read(page, &link("Above"), &format!("License on {label}"));
            image(page, &destination(&html, "src", "\" alt=\"Logo\""));

            let folder = resolve(page, &link("Folder"));
            let saved = root.join("folder-headers");
            let folder = &folder[Position::BeforePath..];
            let (status, headers, _) = request_with_headers(&base, folder, &[], &saved);
            assert_eq!(status, 302, "{page} {folder}");
            let tree = header_value(&headers, "location").unwrap();
            assert_eq!(
                tree,
                format!("/{path}/-/tree/{reference}/docs?ref_type=heads")
            );
            assert_eq!(request(&base, tree, &[]).0, 200, "{tree}");
        }
        assert!(link("Guide").ends_with("#usage"));
        assert_eq!(link("Site"), "https://example.test/a");
        assert_eq!(link("Mail"), "mailto:a@example.test");
        for (text, slug) in [("Install", "install"), ("Again", "install-1")] {
            assert_eq!(link(text), format!("#{slug}"));
            let heading = format!(
                r##"<h2 id="user-content-{slug}">Install<a class="anchor" href="#{slug}""##
            );
            assert_eq!(html.matches(&heading).count(), 1, "{html}");
        }
    }

    let html = rendered("topic/docs", "docs/guide.md");
    for page in [
        format!("/{path}/-/tree/topic/docs/docs"),
        format!("/{path}/-/blob/topic/docs/docs/guide.md"),
    ] {
        read(
            &page,
            &destination(&html, "href", "\">Home</a>"),
            "Translation on topic",
        );
        image(&page, &destination(&html, "src", "\" alt=\"Logo\""));
    }

    post(
        &format!("{scope}/wikis"),
        json!({"title":"home", "content":"# Handbook\n\n## Setup\n\n## Setup\n"}),
    );
    let wiki = format!("/api/v4{scope}/wikis/home?render_html=true");
    let (status, body) = request(&base, &wiki, &[]);
    assert_eq!(status, 200, "{body}");
    let page: Value = serde_json::from_str(&body).unwrap();
    let html = page["content"].as_str().unwrap();
    for slug in ["handbook", "setup", "setup-1"] {
        assert!(
            html.contains(&format!(r##" id="user-content-{slug}">"##)),
            "{html}"
        );
        assert!(
            html.contains(&format!(r##"<a class="anchor" href="#{slug}""##)),
            "{html}"
        );
    }
}
