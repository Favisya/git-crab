use super::{
    Postgres,
    deploy_keys::{api, auth_for},
    request, serve,
    webhook_queue::Receipt,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::net::TcpListener;

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn bamboo_and_teamcity_trigger_only_matching_builds_and_stop_on_disable() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "build-owner");
    let receiver = TcpListener::bind("127.0.0.1:0").unwrap();
    receiver.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", receiver.local_addr().unwrap());
    let mut command = db.forge();
    command.env("FORGE_WEBHOOK_LOCAL_ORIGINS", &origin);
    let (_app, base) = serve(command, root.path());
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"builds","initialize_with_readme":true})),
        201,
    );
    let path = format!("/api/v4/projects/{}", project["id"]);
    let post = |suffix: &str, body: Value| {
        api(
            &base,
            &format!("{path}/{suffix}"),
            &owner,
            "POST",
            Some(body),
            201,
        )
    };
    let commit = |file: &str, branch: &str, start: Option<&str>| {
        post(
            &format!("repository/files/{file}"),
            json!({"branch":branch,"start_branch":start,"content":"test","commit_message":file}),
        );
    };
    let auth = format!("Basic {}", STANDARD.encode("agent:synthetic+password"));
    let bamboo = format!("{path}/integrations/bamboo");
    let mut data = json!({"bamboo_url":format!("{origin}/bamboo/"),"build_key":"plan&secret","username":"agent","password":"synthetic+password","push_events":true});
    let saved = api(&base, &bamboo, &owner, "PUT", Some(data.clone()), 200);
    assert_eq!(
        saved["properties"],
        json!({"bamboo_url":data["bamboo_url"],"username":"agent","enable_ssl_verification":true})
    );
    let receive_bamboo = || {
        let receipt = Receipt::receive_method(
            &receiver,
            "GET",
            "/bamboo/updateAndBuild.action?buildKey=plan%26secret&os_authType=basic",
        );
        assert_eq!(receipt.headers["authorization"], auth);
        assert!(receipt.body.is_empty());
        receipt
    };
    commit("first.txt", "main", None);
    let mut first = receive_bamboo();
    first.respond("503 Service Unavailable");
    let mut retry = receive_bamboo();
    assert_eq!(
        first.headers["idempotency-key"],
        retry.headers["idempotency-key"]
    );
    retry.respond("200 OK");
    data["push_events"] = json!(false);
    api(&base, &bamboo, &owner, "PUT", Some(data), 200);
    commit("disabled.txt", "main", None);
    api(&base, &bamboo, &owner, "DELETE", None, 204);

    let teamcity = format!("{path}/integrations/teamcity");
    let settings = json!({"teamcity_url":format!("{origin}/team"),"build_type":"Build&Check\"","username":"agent","password":"synthetic+password","push_events":true,"merge_requests_events":true});
    let saved = api(&base, &teamcity, &owner, "PUT", Some(settings.clone()), 200);
    assert_eq!(saved["properties"]["enable_ssl_verification"], false);
    assert!(saved["properties"].get("password").is_none());
    let receive_teamcity = |branch: &str, status: &str| {
        let mut receipt = Receipt::receive_at(&receiver, "/team/httpAuth/app/rest/buildQueue");
        assert_eq!(receipt.headers["content-type"], "application/xml");
        assert_eq!(receipt.headers["authorization"], auth);
        assert_eq!(
            receipt.body,
            format!(
                r#"<build branchName="{branch}"><buildType id="Build&amp;Check&quot;"/></build>"#
            )
            .as_bytes()
        );
        receipt.respond(status);
    };
    commit("branch.txt", "topic", Some("main"));
    receive_teamcity("topic", "200 OK");
    let mr = post(
        "merge_requests",
        json!({"source_branch":"topic","target_branch":"main","title":"Review"}),
    );
    receive_teamcity("topic", "200 OK");
    api(
        &base,
        &format!("{path}/merge_requests/{}", mr["iid"]),
        &owner,
        "PUT",
        Some(json!({"title":"Edited"})),
        200,
    );
    // A title edit does not queue a build. A change to the open MR produces only one build.
    commit("marker.txt", "main", None);
    receive_teamcity("main", "200 OK");
    commit("revision.txt", "topic", None);
    receive_teamcity("topic", "200 OK");
    commit("final.txt", "main", None);
    receive_teamcity("main", "429 Too Many Requests");
    api(&base, &teamcity, &owner, "DELETE", None, 204);
    std::thread::sleep(std::time::Duration::from_millis(2300));
    assert_eq!(
        receiver.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn diffblue_and_harbor_resolve_current_credentials_when_the_runner_claims_the_job() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "diffblue-owner");
    let developer = auth_for(&db, "diffblue-dev");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut command = db.forge();
    command.env("FORGE_WEBHOOK_LOCAL_ORIGINS", &origin);
    let (_app, base) = serve(command, root.path());
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"cover","visibility":"private","initialize_with_readme":true})),
        201,
    );
    let path = format!("/api/v4/projects/{}", project["id"]);
    let settings = format!("{path}/integrations/diffblue-cover");
    let developer_id = api(&base, "/api/v4/user", &developer, "GET", None, 200)["id"].clone();
    let post = |suffix: &str, body: Value| {
        api(
            &base,
            &format!("{path}/{suffix}"),
            &owner,
            "POST",
            Some(body),
            201,
        )
    };
    post("members", json!({"user_id":developer_id,"access_level":30}));
    let config = |secret: &str| json!({"diffblue_license_key":"test-license","diffblue_access_token_name":"cover-config","diffblue_access_token_secret":secret});
    api(
        &base,
        &settings,
        &developer,
        "PUT",
        Some(config("unauthorized")),
        403,
    );
    let put = |secret: &str| {
        let saved = api(&base, &settings, &owner, "PUT", Some(config(secret)), 200);
        assert_eq!(
            saved["properties"],
            json!({"diffblue_access_token_name":"cover-config"})
        );
    };
    put("before-rotation");
    api(&base, &settings, &developer, "GET", None, 403);
    let yaml = "cover:\n  tags: [cover]\n  parallel: 3\n  variables:\n    DIFFBLUE_ACCESS_TOKEN_NAME: yaml\n  script: echo ready\n";
    post(
        "repository/files/.gitlab-ci.yml",
        json!({"branch":"main","content":yaml,"commit_message":"Configure [skip ci]"}),
    );
    post(
        "variables",
        json!({"key":"DIFFBLUE_ACCESS_TOKEN_NAME","value":"project","protected":false}),
    );
    let runner = api(
        &base,
        "/api/v4/user/runners",
        &owner,
        "POST",
        Some(
            json!({"runner_type":"project_type","project_id":project["id"],"tag_list":["cover"],"run_untagged":false}),
        ),
        201,
    );
    let claim_path = root.path().join("request.json");
    std::fs::write(&claim_path,json!({
        "token":runner["token"],"system_id":"s_cover_fixture",
        "info":{"name":"gitlab-runner","version":"19.6.0","platform":"linux","architecture":"amd64"}
    }).to_string()).unwrap();
    let claim = || {
        let (status, response) = request(
            &base,
            "/api/v4/jobs/request",
            &["--json", &format!("@{}", claim_path.display())],
        );
        assert_eq!(status, 201);
        let job: Value = serde_json::from_str(&response).unwrap();
        job["variables"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| {
                let key = v["key"].as_str().unwrap();
                key.starts_with("DIFFBLUE_") || key.starts_with("HARBOR_")
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    post("pipeline", json!({"ref":"main"}));
    put("after-rotation");
    let harbor = format!("{path}/integrations/harbor");
    let configure = |password: &str, status| {
        api(
            &base,
            &harbor,
            &owner,
            "PUT",
            Some(json!({
                "url":origin, "project_name":"qa-demo","username":"robot$ci","password":password
            })),
            status,
        )
    };
    configure("short", 400);
    let saved = configure("harbor-password", 200);
    assert_eq!(
        saved["properties"],
        json!({"url":origin,"project_name":"qa-demo","username":"robot$ci"})
    );
    let vars = claim();
    let (registry, vars) = vars.split_at(6);
    for (variable, (key, value)) in registry.iter().zip([
        ("HARBOR_URL", origin.as_str()),
        ("HARBOR_HOST", "127.0.0.1"),
        ("HARBOR_OCI", &origin.replacen("http:", "oci:", 1)),
        ("HARBOR_PROJECT", "qa-demo"),
        ("HARBOR_USERNAME", "robot$$ci"),
        ("HARBOR_PASSWORD", "harbor-password"),
    ]) {
        assert_eq!(variable["key"], key);
        assert!(variable["value"] == value);
        assert_eq!(variable["public"], key != "HARBOR_PASSWORD");
        assert_eq!(variable["masked"], key == "HARBOR_PASSWORD");
    }
    api(&base, &harbor, &owner, "DELETE", None, 204);
    assert_eq!(vars.len(), 5);
    for (variable, (key, value)) in vars.iter().zip([
        ("DIFFBLUE_LICENSE_KEY", "test-license"),
        ("DIFFBLUE_ACCESS_TOKEN_NAME", "cover-config"),
        ("DIFFBLUE_ACCESS_TOKEN", "after-rotation"),
    ]) {
        assert_eq!(variable["key"], key);
        assert!(variable["value"] == value);
        assert_eq!(variable["public"], false);
        assert_eq!(variable["masked"], true);
    }
    assert_eq!(vars[3]["value"], "yaml");
    assert_eq!(vars[4]["value"], "project");
    api(&base, &settings, &owner, "DELETE", None, 204);
    assert_eq!(claim(), vars[3..]);
    put("reactivated");
    assert_eq!(claim().len(), 5);
    post("repository/branches", json!({"branch":"dev","ref":"main"}));
    api(
        &base,
        &format!("{path}/pipeline"),
        &developer,
        "POST",
        Some(json!({"ref":"dev"})),
        201,
    );
    api(
        &base,
        &format!("{path}/members/{developer_id}"),
        &owner,
        "DELETE",
        None,
        204,
    );
    let remaining = claim();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["value"], "yaml");
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn service_hooks_address_the_project_and_keep_credentials_out_of_payloads() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "service-owner");
    let receiver = TcpListener::bind("127.0.0.1:0").unwrap();
    receiver.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", receiver.local_addr().unwrap());
    let mut command = db.forge();
    let https = format!("https://{}", receiver.local_addr().unwrap());
    command.env("FORGE_WEBHOOK_LOCAL_ORIGINS", format!("{origin},{https}"));
    let (_app, base) = serve(command, root.path());
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"service-project","initialize_with_readme":true})),
        201,
    );
    let path = format!("/api/v4/projects/{}", project["id"]);
    let configure = |slug: &str, data: Value, status| {
        let route = format!("{path}/integrations/{slug}");
        let saved = api(&base, &route, &owner, "PUT", Some(data), status);
        if status == 200 {
            assert_eq!(saved, api(&base, &route, &owner, "GET", None, 200));
            assert!(!saved.to_string().contains("hidden"));
        }
        saved
    };
    let remove = |slug: &str| {
        api(
            &base,
            &format!("{path}/integrations/{slug}"),
            &owner,
            "DELETE",
            None,
            204,
        );
    };
    let post = |suffix: &str, body: Value| {
        api(
            &base,
            &format!("{path}/{suffix}"),
            &owner,
            "POST",
            Some(body),
            201,
        )
    };
    let commit = |file: &str, branch: &str, start: Option<&str>| {
        post(
            &format!("repository/files/{file}"),
            json!({
                "branch":branch, "start_branch":start, "content":"synthetic file",
                "commit_message":format!("Add {file}")
            }),
        );
    };
    let receive = |target: &str, event: &str| {
        let mut receipt = Receipt::receive_at(&receiver, target);
        assert_eq!(receipt.headers["content-type"], "application/json");
        assert_eq!(receipt.headers["x-gitlab-event"], event);
        assert_eq!(
            receipt.headers["idempotency-key"],
            receipt.headers["webhook-id"]
        );
        if event == "Push Hook" {
            let basic = STANDARD.encode("builder:hidden:password");
            assert_eq!(receipt.headers["authorization"], format!("Basic {basic}"));
        } else {
            assert!(!receipt.headers.contains_key("authorization"));
        }
        let body: Value = serde_json::from_slice(&receipt.body).unwrap();
        assert_eq!(body["project"]["id"], project["id"]);
        assert!(!body.to_string().contains("hidden"));
        receipt.respond(if target.starts_with("/api/update-package") {
            "202 Accepted"
        } else {
            "200 OK"
        });
        body
    };

    configure(
        "jenkins",
        json!({"jenkins_url":origin,"project_name":"demo","password":"hidden"}),
        400,
    );
    configure(
        "jenkins",
        json!({"jenkins_url":origin,"project_name":"demo","username":"builder"}),
        400,
    );
    configure(
        "drone-ci",
        json!({"drone_url":"http://127.0.0.1:1","token":"hidden"}),
        400,
    );
    configure("packagist", json!({"username":"user","token":" "}), 400);
    configure(
        "squash-tm",
        json!({"url":origin,"token":"x".repeat(256)}),
        400,
    );
    let jenkins = configure(
        "jenkins",
        json!({
            "jenkins_url":format!("{origin}/ci/"),"project_name":"folder/my job",
            "username":"builder","password":"hidden:password","push_events":true
        }),
        200,
    );
    assert_eq!(jenkins["properties"]["enable_ssl_verification"], true);
    assert_eq!(jenkins["merge_requests_events"], false);
    assert_eq!(jenkins["tag_push_events"], false);
    // Repointing a service must not reuse the previous destination's password.
    configure(
        "jenkins",
        json!({
            "jenkins_url":format!("{origin}/other"),"project_name":"demo","username":"builder"
        }),
        400,
    );
    commit("topic.txt", "topic", Some("main"));
    let push = receive("/ci/project/folder/my%20job", "Push Hook");
    assert_eq!(push["object_kind"], "push");
    assert_eq!(push["ref"], "refs/heads/topic");
    remove("jenkins");

    for (url, flag, expected) in [
        (&https, None, false),
        (&https, Some(true), true),
        (&origin, None, true),
        (&https, Some(false), false),
        (&origin, None, false),
    ] {
        let mut data = json!({"drone_url":url,"token":"hidden"});
        if let Some(flag) = flag {
            data["enable_ssl_verification"] = json!(flag);
        }
        let saved = configure("drone-ci", data, 200);
        assert_eq!(saved["properties"]["enable_ssl_verification"], expected);
    }
    let drone = configure(
        "drone-ci",
        json!({
            "drone_url":format!("{origin}/ci"),"token":"hidden&token",
            "enable_ssl_verification":false,"push_events":true,"merge_requests_events":true
        }),
        200,
    );
    assert_eq!(drone["properties"]["enable_ssl_verification"], false);
    let drone_path =
        "/ci/hook?owner=service-owner&name=service-project&access_token=hidden%26token";
    commit("drone.txt", "main", None);
    assert_eq!(
        receive(drone_path, "Service Hook")["ref"],
        "refs/heads/main"
    );
    let mr = post(
        "merge_requests",
        json!({"source_branch":"topic","target_branch":"main","title":"Review"}),
    );
    let opened = receive(drone_path, "Service Hook");
    assert_eq!(opened["object_attributes"]["iid"], mr["iid"]);
    assert_eq!(opened["object_attributes"]["action"], "open");
    // Neither a title edit nor a duplicate source push should start another build.
    api(
        &base,
        &format!("{path}/merge_requests/{}", mr["iid"]),
        &owner,
        "PUT",
        Some(json!({"title":"Edited"})),
        200,
    );
    commit("revision.txt", "topic", None);
    let revision = receive(drone_path, "Service Hook");
    assert_eq!(revision["object_kind"], "merge_request");
    assert_eq!(revision["object_attributes"]["action"], "update");
    assert!(revision["object_attributes"]["oldrev"].is_string());
    remove("drone-ci");

    configure(
        "packagist",
        json!({"server":origin,"username":"user+name","token":"hidden#value","push_events":true}),
        200,
    );
    commit("package.txt", "main", None);
    let package = receive(
        "/api/update-package?username=user%2Bname&apiToken=hidden%23value",
        "Service Hook",
    );
    assert_eq!(package["commits"][0]["title"], "Add package.txt");
    remove("packagist");

    configure(
        "squash-tm",
        json!({
            "url":format!("{origin}/issue"),"token":"hidden?value","issues_events":true,"confidential_issues_events":true
        }),
        200,
    );
    for (private, event) in [(false, "issue"), (true, "confidential_issue")] {
        let issue = post("issues", json!({"title":event,"confidential":private}));
        let delivered = receive("/issue?token=hidden%3Fvalue", "Issue Hook");
        assert_eq!(delivered["event_type"], event);
        assert_eq!(delivered["object_kind"], "issue");
        assert_eq!(delivered["object_attributes"]["iid"], issue["iid"]);
        assert_eq!(delivered["object_attributes"]["confidential"], private);
    }
    remove("squash-tm");

    // A tracker only checks reachability. It must not receive the commit
    // payload, integration headers, or authentication from another service.
    configure(
        "redmine",
        json!({
            "project_url":format!("{origin}/tracker#overview"),
            "issues_url":format!("{origin}/tracker/:id"),
            "new_issue_url":format!("{origin}/tracker/new")
        }),
        200,
    );
    commit("tracker.txt", "main", None);
    let mut probe = Receipt::receive_method(&receiver, "HEAD", "/tracker");
    for key in [
        "authorization",
        "x-gitlab-event",
        "x-gitlab-token",
        "idempotency-key",
    ] {
        assert!(!probe.headers.contains_key(key));
    }
    assert!(probe.body.is_empty());
    probe.respond("204 No Content");
    remove("redmine");

    // Buildkite's receiver is fixed to its public host. Test configuration only.
    let buildkite = configure(
        "buildkite",
        json!({
            "project_url":format!("{origin}/pipeline"),"token":"hidden:status","enable_ssl_verification":false,
            "push_events":false,"merge_requests_events":false,"tag_push_events":false
        }),
        200,
    );
    assert_eq!(buildkite["properties"]["enable_ssl_verification"], true);
    remove("buildkite");
}
