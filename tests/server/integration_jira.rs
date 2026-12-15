use super::{
    Postgres, checked,
    deploy_keys::{api, auth_for},
    request, serve,
    webhook_queue::Receipt,
};
use serde_json::{Value, json};
use std::{net::TcpListener, process::Command};

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn jira_uses_project_or_group_settings_without_publishing_credentials() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "jira-owner");
    let maintainer = auth_for(&db, "jira-maintainer");
    let developer = auth_for(&db, "jira-developer");
    let outsider = auth_for(&db, "jira-outsider");
    let receiver = TcpListener::bind("127.0.0.1:0").unwrap();
    receiver.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", receiver.local_addr().unwrap());
    let blocked = TcpListener::bind("127.0.0.1:0").unwrap();
    blocked.set_nonblocking(true).unwrap();
    let mut command = db.forge();
    command.env("FORGE_WEBHOOK_LOCAL_ORIGINS", &origin);
    let (_app, base) = serve(command, root.path());
    let call =
        |method: &str, path: &str, data, status| api(&base, path, &owner, method, data, status);
    let group = call(
        "POST",
        "/api/v4/groups",
        Some(json!({"name":"triage","path":"triage","visibility":"private"})),
        201,
    );
    call(
        "POST",
        "/api/v4/projects",
        Some(
            json!({"namespace_id":group["id"],"name":"site","visibility":"private","initialize_with_readme":true}),
        ),
        201,
    );
    for (user, role) in [(&maintainer, 40), (&developer, 30)] {
        let id = api(&base, "/api/v4/user", user, "GET", None, 200)["id"].clone();
        call(
            "POST",
            "/api/v4/groups/triage/members",
            Some(json!({"user_id":id,"access_level":role})),
            201,
        );
    }
    let project = "/api/v4/projects/triage%2Fsite";
    let shared = "/api/v4/groups/triage/integrations/jira";
    let child = "/api/v4/projects/triage%2Fsite/integrations/jira";
    let alias = "/api/v4/projects/triage%2Fsite/services/jira";
    let nav = "/api/project-navigation/wiki/triage%2Fsite";
    let markup = "/api/v4/markdown";
    let prose = json!({"text":"Task WEB-7 and \u{60}WEB-8\u{60} and [WEB-9](/help)", "project":"triage/site","gfm":true});
    let markdown = || {
        call("POST", markup, Some(prose.clone()), 201)["html"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    call(
        "POST",
        &format!("{project}/repository/files/topic.txt"),
        Some(
            json!({"branch":"topic","start_branch":"main","content":"Topic","commit_message":"Topic"}),
        ),
        201,
    );
    let mr = call(
        "POST",
        &format!("{project}/merge_requests"),
        Some(
            json!({"source_branch":"topic","target_branch":"main","title":"Review","description":prose["text"]}),
        ),
        201,
    );
    let page = format!("/triage/site/-/merge_requests/{}", mr["iid"]);
    let stock = std::env::var_os("FORGE_STOCK_ASSETS_DIR").is_some();
    let overview = || {
        let header = format!("@{}", owner.path().display());
        let (code, body) = request(&base, &page, &["-H", &header]);
        assert_eq!(code, 200);
        body
    };
    let web = format!("{origin}/site");
    let api_url = format!("{origin}/private-api");
    let mut config = json!({
        "url":format!("{web}/"),"api_url":format!("{api_url}/"),"password":"synthetic-group-secret",
        "jira_auth_type":1,"jira_issue_transition_id":"5;11,20","project_keys":[" WEB ","QA","WEB",""],
        "commit_events":false,"merge_requests_events":false,"comment_on_event_enabled":false,
        "issues_enabled":"true"
    });
    let server_info = |prefix: &str, bearer: &str| {
        let path = format!("/{prefix}/rest/api/2/serverInfo");
        let mut receipt = Receipt::receive_method(&receiver, "GET", &path);
        assert!(receipt.headers["authorization"] == format!("Bearer {bearer}"));
        // Unavailable ServerInfo falls back to deployment type by host.
        receipt.respond("503 Service Unavailable");
    };
    api(&base, shared, &maintainer, "PUT", Some(config.clone()), 403);
    api(&base, child, &developer, "PUT", Some(config.clone()), 403);
    api(&base, child, &outsider, "GET", None, 404);
    for (key, value) in [
        ("password", json!("")),
        ("jira_auth_type", json!(0)),
        ("jira_auth_type", json!(8)),
        ("project_keys", json!("WEB,QA")),
        ("jira_issue_regex", json!("(")),
        ("url", json!("javascript:void(1)")),
        (
            "api_url",
            json!(format!("http://{}", blocked.local_addr().unwrap())),
        ),
    ] {
        let mut invalid = config.clone();
        invalid[key] = value;
        call("PUT", shared, Some(invalid), 400);
    }
    call("GET", shared, None, 404);
    let saved = call("PUT", shared, Some(config.clone()), 200);
    server_info("private-api", "synthetic-group-secret");
    assert_eq!(
        saved["properties"],
        json!({
            "url":web,"api_url":api_url,"username":null,"jira_auth_type":1,
            "jira_issue_regex":null,"jira_issue_prefix":null,
            "jira_issue_transition_id":"5;11,20","issues_enabled":true,"project_keys":["WEB","QA"]
        })
    );
    assert!(!saved.to_string().contains("synthetic-group-secret"));
    for field in [
        "commit_events",
        "merge_requests_events",
        "comment_on_event_enabled",
    ] {
        assert_eq!(saved[field], false);
    }
    assert_eq!(saved, call("GET", shared, None, 200));
    let encrypted=checked(Command::new("psql").args(["-d",db.dsn.as_str(),"-Anqt","-c",
        "SELECT properties IS NOT NULL AND position(convert_to('synthetic-group-secret','UTF8') IN properties)=0 FROM integrations WHERE slug='jira'"]));
    assert_eq!(encrypted, b"t\n");
    let inherited = api(&base, alias, &maintainer, "GET", None, 200);
    assert_eq!(inherited["inherited"], true);
    assert_eq!(inherited["properties"], saved["properties"]);
    api(&base, child, &developer, "GET", None, 403);
    api(&base, markup, &outsider, "POST", Some(prose.clone()), 404);
    let menu = api(&base, nav, &developer, "GET", None, 200);
    assert_eq!(menu["tracker"]["title"], "Jira issues");
    assert!(
        menu["tracker"]["link"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{web}?atlOrigin="))
    );
    assert!(!menu.to_string().contains("private-api"));
    assert!(!menu.to_string().contains("synthetic-group-secret"));
    let html = markdown();
    assert!(html.contains(&format!("{web}/browse/WEB-7?atlOrigin=")));
    assert!(!html.contains("/browse/WEB-8"));
    assert!(!html.contains("/browse/WEB-9"));
    assert!(!html.contains("private-api"));
    if stock {
        let html = overview();
        assert!(html.contains("/browse/WEB-7?atlOrigin="));
        assert!(!html.contains("synthetic-group-secret"));
        assert!(!html.contains("private-api"));
    }
    call(
        "PUT",
        &format!("{project}/integrations/clickup"),
        Some(json!({"project_url":web,"issues_url":format!("{web}/:id")})),
        400,
    );
    let local = format!("{origin}/local");
    let mut change = json!({"url":local,"jira_auth_type":1,"use_inherited_settings":false,"jira_issue_prefix":"ref#"});
    api(&base, child, &maintainer, "PUT", Some(change.clone()), 400);
    change["password"] = json!("synthetic-child-secret");
    let own = api(&base, child, &maintainer, "PUT", Some(change), 200);
    server_info("local", "synthetic-child-secret");
    assert!(own["properties"]["api_url"].is_null());
    assert_eq!(own["inherited"], false);
    assert!(!own.to_string().contains("synthetic-child-secret"));
    assert!(!markdown().contains("/browse/WEB-7"));
    let local_ref = call(
        "POST",
        markup,
        Some(json!({"text":"ref#WEB-7","project":"triage/site","gfm":true})),
        201,
    );
    assert!(
        local_ref["html"]
            .as_str()
            .unwrap()
            .contains("/local/browse/WEB-7?atlOrigin=")
    );
    config["use_inherited_settings"] = json!(true);
    config["password"] = json!("unused-for-inheritance");
    api(&base, child, &maintainer, "PUT", Some(config), 200);
    assert_eq!(call("GET", child, None, 200)["inherited"], true);
    assert!(markdown().contains("/site/browse/WEB-7?atlOrigin="));
    call("DELETE", shared, None, 204);
    assert!(!markdown().contains("/browse/WEB-7"));
    assert!(call("GET", nav, None, 200).get("tracker").is_none());
    if stock {
        assert!(!overview().contains("/browse/WEB-7"));
    }
    assert_eq!(
        receiver.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(
        blocked.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn jira_resumes_the_pending_link_and_transition_without_repeating_successful_writes() {
    let dir = tempfile::tempdir().unwrap();
    let db = Postgres::start(dir.path());
    let owner = auth_for(&db, "jira-writer");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut command = db.forge();
    command.env("FORGE_WEBHOOK_LOCAL_ORIGINS", &origin);
    let (_app, base) = serve(command, dir.path());
    let p = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"bridge","initialize_with_readme":true})),
        201,
    );
    let path = format!("/api/v4/projects/{}", p["id"]);
    let settings = format!("{path}/integrations/jira");
    let receive = |method: &str, sub: &str| {
        let message = Receipt::receive_method(&listener, method, &format!("/rest/api/2/{sub}"));
        assert!(message.headers["authorization"] == "Bearer synthetic");
        message
    };
    let get = |sub: &str, reply: Value| receive("GET", sub).respond_json(&reply);
    let post = |sub: &str, success: bool| {
        let mut r = receive("POST", sub);
        let body: Value = serde_json::from_slice(&r.body).unwrap();
        r.respond(if success {
            "201 Created"
        } else {
            "503 Service Unavailable"
        });
        body
    };
    api(
        &base,
        &settings,
        &owner,
        "PUT",
        Some(json!({
            "url":origin, "password":"synthetic","jira_auth_type":1,"jira_issue_transition_id":"5,11"
        })),
        200,
    );
    get("serverInfo", json!({"deploymentType":"Server"}));
    let commit = |name: &str, message: &str| {
        api(
            &base,
            &format!("{path}/repository/files/{name}"),
            &owner,
            "POST",
            Some(json!({
                "content":"test", "branch":"main", "commit_message":message
            })),
            201,
        );
    };
    let issue = json!({"id":"546","key":"TASK-1","fields":{"resolution":null}});
    commit("new.txt", "Mention TASK-1, also TASK-1");
    get("issue/TASK-1", issue.clone());
    get("issue/546/remotelink", json!([]));
    let comment = post("issue/546/comment", true);
    let link = post("issue/546/remotelink", false);
    assert!(comment["body"].as_str().unwrap().contains("/-/commit/"));
    let mut updated = issue.clone();
    updated["fields"]["comment"] = json!({"comments":[comment]});
    get("issue/TASK-1", updated);
    get("issue/546/remotelink", json!([]));
    assert_eq!(post("issue/546/remotelink", true), link);
    commit("done.txt", "Fixes TASK-1");
    get("issue/TASK-1", issue.clone());
    assert_eq!(post("issue/546/transitions", true)["transition"]["id"], "5");
    assert_eq!(
        post("issue/546/transitions", false)["transition"]["id"],
        "11"
    );
    get("issue/TASK-1", issue.clone());
    assert_eq!(
        post("issue/546/transitions", true)["transition"]["id"],
        "11"
    );
    let mut closed = issue;
    closed["fields"]["resolution"] = json!({"name":"Done"});
    get("issue/TASK-1", closed);
    get("issue/546/remotelink", json!([]));
    post("issue/546/comment", true);
    assert_eq!(
        post("issue/546/remotelink", true)["object"]["status"]["resolved"],
        true
    );
    commit("cancel.txt", "Mention TASK-2");
    receive("GET", "issue/TASK-2").respond("503 Service Unavailable");
    api(&base, &settings, &owner, "DELETE", None, 204);
    assert_eq!(
        checked(Command::new("psql").args([
            "-XqAt",
            db.dsn.as_str(),
            "-c",
            "SELECT count(*) FROM integration_deliveries"
        ])),
        b"0\n"
    );
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn jira_discards_superseded_issue_merge_request_and_note_retries() {
    let dir = tempfile::tempdir().unwrap();
    let db = Postgres::start(dir.path());
    let owner = auth_for(&db, "jira-editor");
    let editor = auth_for(&db, "jira-maintainer");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut command = db.forge();
    command.env("FORGE_WEBHOOK_LOCAL_ORIGINS", &origin);
    let (_app, base) = serve(command, dir.path());
    let call =
        |method: &str, path: &str, body, status| api(&base, path, &owner, method, body, status);
    let p = call(
        "POST",
        "/api/v4/projects",
        Some(json!({"name":"triage","initialize_with_readme":true})),
        201,
    );
    let project = format!("/api/v4/projects/{}", p["id"]);
    call(
        "POST",
        &format!("{project}/repository/files/topic.txt"),
        Some(
            json!({"branch":"topic","start_branch":"main","content":"Topic","commit_message":"Topic"}),
        ),
        201,
    );
    call(
        "PUT",
        &format!("{project}/integrations/jira"),
        Some(json!({"url":origin, "password":"synthetic","jira_auth_type":1})),
        200,
    );
    let get = |sub: &str| Receipt::receive_method(&listener, "GET", &format!("/rest/api/2/{sub}"));
    get("serverInfo").respond_json(&json!({"deploymentType":"Server"}));
    let sql = |statement: &str| {
        checked(Command::new("psql").args(["-XqAt", db.dsn.as_str(), "-c", statement]))
    };
    let replace = |key: &str, path: &str, change: Option<Value>| {
        get(&format!("issue/{key}")).respond("503 Service Unavailable");
        // Pause the real retry until the REST change commits. The test should
        // not depend on issuing a second HTTP request within two seconds.
        super::wait_for(10, "Jira retry", || {
            (sql("UPDATE integration_deliveries SET available_at=now()+interval '1 hour' WHERE attempts=1 RETURNING attempts")==b"1\n").then_some(())
        });
        if change.is_some() {
            call("PUT", path, change, 200);
        } else {
            call("DELETE", path, None, 204);
        }
        sql("UPDATE integration_deliveries SET available_at=now() WHERE attempts=1");
        super::wait_for(10, "stale Jira delivery cancellation", || {
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            (sql("SELECT count(*) FROM integration_deliveries") == b"0\n").then_some(())
        });
    };
    let create = |path: &str, body, field: &str| {
        let saved = call("POST", path, Some(body), 201);
        format!("{path}/{}", saved[field])
    };
    let issues = format!("{project}/issues");
    let deleted = create(&issues, json!({"title":"APP-1"}), "iid");
    replace("APP-1", &deleted, None);
    let issue = create(
        &issues,
        json!({"title":"Triage","description":"See APP-2"}),
        "iid",
    );
    replace("APP-2", &issue, Some(json!({"description":"Removed"})));
    let note = create(&format!("{issue}/notes"), json!({"body":"APP-3"}), "id");
    replace("APP-3", &note, None);
    let review = create(
        &format!("{project}/merge_requests"),
        json!({"source_branch":"topic","target_branch":"main","title":"Review APP-4"}),
        "iid",
    );
    replace("APP-4", &review, Some(json!({"title":"Review"})));
    let comment = create(&format!("{review}/notes"), json!({"body":"APP-5"}), "id");
    replace("APP-5", &comment, Some(json!({"body":"Withdrawn"})));
    // The edit belongs to the maintainer, even though the webhook user
    // remains the note author. Existing references deduplicate in Jira.
    let id = api(&base, "/api/v4/user", &editor, "GET", None, 200)["id"].clone();
    call(
        "POST",
        &format!("{project}/members"),
        Some(json!({"user_id":id,"access_level":40})),
        201,
    );
    let edit = |body: &str, status| {
        api(
            &base,
            &comment,
            &editor,
            "PUT",
            Some(json!({"body":body})),
            status,
        )
    };
    edit("Added APP-6", 200);
    let remote = json!({"id":"6","key":"APP-6","fields":{}});
    get("issue/APP-6").respond_json(&remote);
    get("issue/6/remotelink").respond_json(&json!([]));
    let mut created = Receipt::receive_method(&listener, "POST", "/rest/api/2/issue/6/comment");
    let posted: Value = serde_json::from_slice(&created.body).unwrap();
    assert!(
        posted["body"]
            .as_str()
            .unwrap()
            .contains("/jira-maintainer]")
    );
    assert!(!posted["body"].as_str().unwrap().contains("/jira-editor]"));
    created.respond("201 Created");
    Receipt::receive_method(&listener, "POST", "/rest/api/2/issue/6/remotelink")
        .respond("201 Created");
    edit("Added APP-6, also APP-7", 200);
    get("issue/APP-6")
        .respond_json(&json!({"id":"6","key":"APP-6","fields":{"comment":{"comments":[posted]}}}));
    // Demoting the editor invalidates the delayed mention on another user's
    // note, even though the editor can still read the project.
    replace(
        "APP-7",
        &format!("{project}/members/{id}"),
        Some(json!({"access_level":30})),
    );
    edit("Unauthorized APP-8", 403);
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn jira_closes_an_issue_from_an_earlier_commit_when_merging_into_main() {
    let dir = tempfile::tempdir().unwrap();
    let db = Postgres::start(dir.path());
    let owner = auth_for(&db, "jira-merger");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut command = db.forge();
    command.env("FORGE_WEBHOOK_LOCAL_ORIGINS", &origin);
    let (_app, base) = serve(command, dir.path());
    let call = |method: &str, path: &str, body, status| {
        api(&base, path, &owner, method, Some(body), status)
    };
    let project = call(
        "POST",
        "/api/v4/projects",
        json!({"name":"bridge","initialize_with_readme":true}),
        201,
    );
    let path = format!("/api/v4/projects/{}", project["id"]);
    let files = format!("{path}/repository/files");
    call(
        "POST",
        &format!("{files}/first.txt"),
        json!({"branch":"topic","start_branch":"main","content":"first","commit_message":"Fixes TASK-61"}),
        201,
    );
    call(
        "POST",
        &format!("{files}/second.txt"),
        json!({"branch":"topic","content":"second","commit_message":"Finish topic"}),
        201,
    );
    let reviews = format!("{path}/merge_requests");
    let review = call(
        "POST",
        &reviews,
        json!({"source_branch":"topic","target_branch":"main","title":"Review topic"}),
        201,
    );
    // No push event containing the command has reached the integration.
    call(
        "PUT",
        &format!("{path}/integrations/jira"),
        json!({"url":origin,"password":"synthetic","jira_auth_type":1,"jira_issue_transition_id":"20"}),
        200,
    );
    let get = |sub: &str, reply: Value| {
        Receipt::receive_method(&listener, "GET", &format!("/rest/api/2/{sub}"))
            .respond_json(&reply);
    };
    let post = |sub: &str| {
        let mut r =
            Receipt::receive_method(&listener, "POST", &format!("/rest/api/2/issue/484/{sub}"));
        let body: Value = serde_json::from_slice(&r.body).unwrap();
        r.respond("201 Created");
        body
    };
    get("serverInfo", json!({"deploymentType":"Server"}));
    let merged = call(
        "PUT",
        &format!("{reviews}/{}/merge", review["iid"]),
        json!({"strategy":"merge_commit","merge_commit_message":"Integrate topic"}),
        200,
    );
    let sha = merged["merge_commit_sha"].as_str().unwrap();
    let mut issue = json!({"key":"TASK-61","id":"484","fields":{"resolution": null}});
    get("issue/TASK-61", issue.clone());
    assert_eq!(post("transitions")["transition"]["id"], "20");
    issue["fields"]["resolution"] = json!({"name":"Done"});
    get("issue/TASK-61", issue);
    get("issue/484/remotelink", json!([]));
    let url = format!("{base}/jira-merger/bridge/-/commit/{sha}");
    assert_eq!(
        post("comment")["body"],
        format!("Issue solved with [{sha}|{url}].")
    );
    let link = post("remotelink");
    assert_eq!(link["object"]["status"]["resolved"], true);
    assert_eq!(link["object"]["url"], url);
}
