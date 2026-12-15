use super::{
    Postgres,
    deploy_keys::{api, auth_for},
    request, serve,
};
use serde_json::json;
use std::net::TcpListener;

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn tracker_links_follow_active_project_or_group_and_render_only_in_visible_prose() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "tracker-owner");
    let outsider = auth_for(&db, "tracker-outsider");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut command = db.forge();
    command.env("FORGE_WEBHOOK_LOCAL_ORIGINS", &origin);
    let (_app, base) = serve(command, root.path());
    let group = api(
        &base,
        "/api/v4/groups",
        &owner,
        "POST",
        Some(json!({"name":"triage","path":"triage","visibility":"private"})),
        201,
    );
    for project in ["demo", "child"] {
        api(
            &base,
            "/api/v4/projects",
            &owner,
            "POST",
            Some(json!({"name":project,"namespace_id":group["id"],"visibility":"private"})),
            201,
        );
    }
    let root = "/api/v4/projects/triage%2Fdemo/integrations";
    let nav = "/api/project-navigation/wiki/triage%2Fdemo";
    let markdown = "/api/v4/markdown";
    let config = json!({"project_url":format!("{origin}/p"),"issues_url":format!("{origin}/issues/:id"),"new_issue_url":format!("{origin}/new"),"push_events":false});
    let render = |name: &str, text: &str| {
        api(
            &base,
            markdown,
            &owner,
            "POST",
            Some(json!({"project":format!("triage/{name}"),"text":text,"gfm":true})),
            201,
        )["html"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    api(
        &base,
        &format!("{root}/linear"),
        &owner,
        "PUT",
        Some(json!({"workspace_url":"https://linear.app.invalid/demo"})),
        400,
    );
    let mut invalid = config.clone();
    invalid["issues_url"] = json!("javascript:void(':id')");
    api(
        &base,
        &format!("{root}/redmine"),
        &owner,
        "PUT",
        Some(invalid),
        400,
    );
    let private = format!("@{}", owner.path().display());
    let (status, response) = request(
        &base,
        &format!("{root}/clickup"),
        &[
            "-X",
            "PUT",
            "-H",
            &private,
            "-H",
            "Content-Type: application/json",
            "--data",
            r#"{"project_url":null,"issues_url":"javascript:void(0)"}"#,
        ],
    );
    assert_eq!(status, 400);
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    assert_eq!(
        response["message"],
        r#"Failed to update integration. {:project_url=>["can't be blank", "must be a valid URL"], :issues_url=>["is blocked: Only allowed schemes are http, https"]}"#
    );
    for (slug, label, id) in [
        ("bugzilla", "APP-42", "42"),
        ("clickup", "CU-abcde", "abcde"),
        ("custom-issue-tracker", "APP-42", "42"),
        ("ewm", "bug 42", "42"),
        ("linear", "APP-42", "APP-42"),
        ("phorge", "T42", "T42"),
        ("redmine", "APP-42", "42"),
        ("youtrack", "APP-42", "APP-42"),
    ] {
        let path = format!("{root}/{slug}");
        let mut settings = config.clone();
        let target = match slug {
            "linear" => {
                settings = json!({"workspace_url":"https://linear.app/demo","push_events":false});
                format!("https://linear.app/demo/issue/{id}")
            }
            "phorge" => {
                settings["issues_url"] = json!(format!("{origin}/T:id"));
                format!("{origin}/{id}")
            }
            _ => format!("{origin}/issues/{id}"),
        };
        let row = api(&base, &path, &owner, "PUT", Some(settings), 200);
        assert_eq!(row["active"], true);
        assert_eq!(row["push_events"], false);
        if slug == "phorge" {
            assert_eq!(row["properties"]["issues_url"], format!("{origin}/:id"));
        }
        assert_eq!(request(&base, nav, &[]).0, 404);
        let links = api(&base, nav, &owner, "GET", None, 200);
        assert_eq!(links["tracker"]["title"], row["title"]);
        assert!(!links.to_string().contains("/new"));
        let source = format!(
            "See {label} & <script>bad</script> \x60{label}\x60 [{label}](https://example.test/)\n\n    {label}"
        );
        let rendered = render("demo", &source);
        assert!(
            rendered.contains(&format!("href=\"{target}\"")),
            "{slug}: {rendered}"
        );
        assert_eq!(rendered.matches("data-external-issue=").count(), 1);
        assert!(!rendered.contains("<script>"));
        assert!(!render("child", label).contains("data-external-issue="));
        if slug == "ewm" {
            assert!(render("demo", "task 42b").contains(">task 42</a>b"));
        }
        if slug == "redmine" {
            let payload = r#"{"project":"triage/demo","text":"APP-42","gfm":true}"#;
            let guest = ["-H", "Content-Type: application/json", "--data", payload];
            assert_eq!(request(&base, markdown, &guest).0, 401);
            let preview = "/api/project-navigation/markdown/triage%2Fdemo";
            assert_eq!(request(&base, preview, &guest).0, 404);
            let html = api(
                &base,
                preview,
                &owner,
                "POST",
                Some(json!({"text":"APP-42"})),
                200,
            );
            assert!(html["html"].as_str().unwrap().contains("/issues/42"));
            let extended = render("demo", "APP-42+s APP-42+ APP-123456789012345678901");
            assert!(extended.contains(">APP-42+s</a>"));
            assert!(extended.contains(">APP-42+</a>"));
            assert_eq!(extended.matches("data-external-issue=").count(), 2);
            api(
                &base,
                &format!("{root}/bugzilla"),
                &owner,
                "PUT",
                Some(config.clone()),
                400,
            );
            api(
                &base,
                markdown,
                &outsider,
                "POST",
                Some(json!({"project":"triage/demo","gfm":true,"text":label})),
                404,
            );
            let plain = api(
                &base,
                markdown,
                &owner,
                "POST",
                Some(json!({"project":"triage/demo","text":label})),
                201,
            );
            assert!(
                !plain["html"]
                    .as_str()
                    .unwrap()
                    .contains("data-external-issue=")
            );
        }
        api(&base, &path, &owner, "DELETE", None, 204);
        assert!(
            api(&base, nav, &owner, "GET", None, 200)
                .get("tracker")
                .is_none()
        );
        assert!(!render("demo", label).contains("data-external-issue="));
    }

    let shared = "/api/v4/groups/triage/integrations/redmine";
    let child = "/api/v4/projects/triage%2Fchild/integrations";
    api(&base, shared, &owner, "PUT", Some(config.clone()), 200);
    assert_eq!(
        api(&base, &format!("{child}/redmine"), &owner, "GET", None, 200)["inherited"],
        true
    );
    assert!(render("child", "APP-42").contains("/issues/42"));
    let inherited = format!("{child}/redmine");
    api(&base, &inherited, &owner, "DELETE", None, 204);
    let disabled = api(&base, &inherited, &owner, "GET", None, 200);
    assert_eq!(disabled["active"], false);
    assert!(disabled["properties"]["project_url"].is_null());
    let mut restore = config.clone();
    restore["use_inherited_settings"] = json!(true);
    let restored = api(&base, &inherited, &owner, "PUT", Some(restore), 200);
    assert_eq!(restored["active"], false);
    assert_eq!(restored["inherited"], true);
    assert_eq!(restored["properties"]["project_url"], config["project_url"]);
    assert_eq!(
        api(&base, &inherited, &owner, "GET", None, 200)["active"],
        true
    );
    api(
        &base,
        &format!("{child}/bugzilla"),
        &owner,
        "PUT",
        Some(config.clone()),
        400,
    );
    api(&base, shared, &owner, "DELETE", None, 204);
    assert!(!render("child", "APP-42").contains("/issues/42"));
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn zentao_inherits_only_the_web_link_and_reserves_the_project_tracker() {
    let temp = tempfile::tempdir().unwrap();
    let db = Postgres::start(temp.path());
    let owner = auth_for(&db, "zen-owner");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut command = db.forge();
    command.env("FORGE_WEBHOOK_LOCAL_ORIGINS", &origin);
    let (_app, base) = serve(command, temp.path());
    let call =
        |method: &str, path: &str, data, status| api(&base, path, &owner, method, data, status);
    let group = call(
        "POST",
        "/api/v4/groups",
        Some(json!({"name":"triage","path":"triage","visibility":"public"})),
        201,
    );
    call(
        "POST",
        "/api/v4/projects",
        Some(json!({"name":"site","namespace_id":group["id"],"visibility":"public"})),
        201,
    );
    let shared = "/api/v4/groups/triage/integrations/zentao";
    let child = "/api/v4/projects/triage%2Fsite/integrations";
    let tracker = format!("{child}/zentao");
    let nav = "/api/project-navigation/wiki/triage%2Fsite";
    let web = format!("{origin}/work");
    let endpoint = format!("{origin}/api");
    let mut config =
        json!({"url":web,"api_url":endpoint,"api_token":"","zentao_product_xid":"AA1"});
    call("PUT", shared, Some(config.clone()), 400);
    config["api_token"] = json!("synthetic-hidden-token");
    call("PUT", &tracker, Some(config.clone()), 400);
    let saved = call("PUT", shared, Some(config), 200);
    assert_eq!(
        saved["properties"],
        json!({"url":web,"api_url":endpoint,"zentao_product_xid":"AA1"})
    );
    assert_eq!(saved, call("GET", shared, None, 200));
    assert!(!saved.to_string().contains("synthetic-hidden-token"));
    let list = call("GET", child, None, 200);
    assert_eq!(list[0]["slug"], "zentao");
    assert_eq!(list[0]["inherited"], true);
    for method in ["GET", "DELETE"] {
        call(method, &tracker, None, 404);
    }
    let menu: serde_json::Value = serde_json::from_str(&request(&base, nav, &[]).1).unwrap();
    assert_eq!(menu["tracker"], json!({"title":"ZenTao","link":web}));
    assert!(!menu.to_string().contains(&endpoint));
    let text = call(
        "POST",
        "/api/v4/markdown",
        Some(json!({"text":"APP-1","gfm":true,"project":"triage/site"})),
        201,
    );
    assert_eq!(text["html"], "<p>APP-1</p>\n");
    let other = format!("{child}/linear");
    let linear = Some(json!({"workspace_url":"https://linear.app/testing","push_events":false}));
    call("PUT", &other, linear.clone(), 400);
    call("DELETE", shared, None, 204);
    assert!(call("GET", nav, None, 200).get("tracker").is_none());
    call("PUT", &other, linear, 200);
}

#[test]
#[ignore = "requires PostgreSQL, Git and curl. Set FORGE_STOCK_ASSETS_DIR to exercise the CE MR routes"]
fn merge_request_prose_uses_the_current_tracker_without_rewriting_the_source() {
    let temp = tempfile::tempdir().unwrap();
    let db = Postgres::start(temp.path());
    let owner = auth_for(&db, "review-owner");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut command = db.forge();
    command.env("FORGE_WEBHOOK_LOCAL_ORIGINS", &origin);
    let (_app, base) = serve(command, temp.path());
    let call =
        |method: &str, path: &str, data, status| api(&base, path, &owner, method, data, status);
    call(
        "POST",
        "/api/v4/projects",
        Some(json!({"name":"review","visibility":"private","initialize_with_readme":true})),
        201,
    );
    let project = "/api/v4/projects/review-owner%2Freview";
    call(
        "POST",
        &format!("{project}/repository/files/topic.txt"),
        Some(json!({
            "branch":"topic","start_branch":"main","content":"Topic","commit_message":"Topic"
        })),
        201,
    );
    let description = "See APP-12 and \u{60}APP-13\u{60}";
    let row = call(
        "POST",
        &format!("{project}/merge_requests"),
        Some(json!({
            "title":"Review","description":description,"source_branch":"topic","target_branch":"main"
        })),
        201,
    );
    let iid = &row["iid"];
    let mr = format!("{project}/merge_requests/{iid}");
    call(
        "POST",
        &format!("{mr}/notes"),
        Some(json!({"body":"Review APP-14"})),
        201,
    );
    let tracker = format!("{project}/integrations/clickup");
    call(
        "PUT",
        &tracker,
        Some(json!({
            "project_url":origin,"issues_url":format!("{origin}/issues/:id"),"push_events":false
        })),
        200,
    );
    let preview = "/api/project-navigation/markdown/review-owner%2Freview";
    let page = format!("/review-owner/review/-/merge_requests/{iid}");
    let stock = std::env::var_os("FORGE_STOCK_ASSETS_DIR").is_some();
    if stock {
        let draft = call(
            "POST",
            &format!("{page}/drafts"),
            Some(json!({"draft_note":{"note":"Review APP-15"}})),
            200,
        );
        assert!(
            draft["note_html"]
                .as_str()
                .unwrap()
                .contains("/issues/APP-15")
        );
        let drafts = format!("{page}/drafts");
        assert_eq!(request(&base, &drafts, &[]).0, 404);
        call("PUT", project, Some(json!({"visibility":"public"})), 200);
        let (status, anonymous) = request(&base, &drafts, &[]);
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&anonymous).unwrap(),
            json!([])
        );
    }
    for active in [true, false] {
        if !active {
            call("DELETE", &tracker, None, 204);
        }
        let row = call("GET", &mr, None, 200);
        assert_eq!(row["description"], description);
        let text = Some(json!({"text":row["description"]}));
        let html = call("POST", preview, text.clone(), 200);
        assert_eq!(html.to_string().contains("/issues/APP-12"), active);
        if stock {
            let auth = format!("@{}", owner.path().display());
            let (status, page_html) = request(&base, &page, &["-H", &auth]);
            assert_eq!(status, 200);
            assert_eq!(page_html.contains("/issues/APP-12"), active);
            assert!(!page_html.contains("/issues/APP-13"));
            let target = format!(
                "/review-owner/review/-/preview_markdown?target_type=MergeRequest&target_id={iid}"
            );
            let rendered = call("POST", &target, text, 200);
            assert_eq!(
                rendered["body"]
                    .as_str()
                    .unwrap()
                    .contains("/issues/APP-12"),
                active
            );
            let discussions = call("GET", &format!("{page}/discussions.json"), None, 200);
            assert_eq!(discussions.to_string().contains("/issues/APP-14"), active);
            let drafts = call("GET", &format!("{page}/drafts"), None, 200);
            assert_eq!(
                drafts[0]["note_html"]
                    .as_str()
                    .unwrap()
                    .contains("/issues/APP-15"),
                active
            );
        }
    }
}
