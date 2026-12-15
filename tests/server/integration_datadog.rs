use super::{
    Postgres,
    deploy_keys::{api, auth_for},
    request, serve,
    webhook_queue::Receipt,
};
use serde_json::{Value, json};
use std::{fs, net::TcpListener, time::Duration};

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn datadog_sends_ci_metadata_without_log_contents_and_revokes_queued_events() {
    let dir = tempfile::tempdir().unwrap();
    let db = Postgres::start(dir.path());
    let owner = auth_for(&db, "datadog-owner");
    let other = auth_for(&db, "datadog-outsider");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut command = db.forge();
    command.env("FORGE_WEBHOOK_LOCAL_ORIGINS", &origin);
    let (_app, base) = serve(command, dir.path());
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"visibility","visibility":"private","initialize_with_readme":true})),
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
    post(
        "repository/files/.gitlab-ci.yml",
        json!({
            "branch":"main","content":"check:\n  tags: [observe]\n  script: echo ready\n",
            "commit_message":"Configure CI [skip ci]"
        }),
    );
    let runner = api(
        &base,
        "/api/v4/user/runners",
        &owner,
        "POST",
        Some(
            json!({"runner_type":"project_type","project_id":project["id"],"tag_list":["observe"],"run_untagged":false}),
        ),
        201,
    );
    let endpoint = format!("{path}/integrations/datadog");
    let mut settings = json!({"api_url":format!("{origin}/intake?discard=true"),"api_key":"fixture_key","datadog_env":"qa+01","datadog_service":"CI service","datadog_tags":"one:1\n\ntwo:2,3"});
    let put =
        |value: &Value, code: u16| api(&base, &endpoint, &owner, "PUT", Some(value.clone()), code);
    for (field, invalid) in [
        ("api_key", "invalid value"),
        ("api_url", "file:///tmp/fixture"),
        ("datadog_site", "not a domain"),
        ("datadog_tags", "broken:"),
    ] {
        let mut bad = settings.clone();
        bad[field] = json!(invalid);
        put(&bad, 400);
    }
    let mut padded = settings.clone();
    padded["datadog_service"] = json!("  CI service   ");
    padded["datadog_env"] = json!("   qa+01   ");
    padded["datadog_tags"] = json!("  one:1\n\ntwo:2,3  ");
    let reply = put(&padded, 200);
    let stored = api(&base, &endpoint, &owner, "GET", None, 200);
    for field in ["datadog_service", "datadog_env", "datadog_tags"] {
        assert_eq!(reply["properties"][field], settings[field]);
        assert_eq!(stored["properties"][field], padded[field]);
    }
    let saved = put(&settings, 200);
    assert!(!saved.to_string().contains("fixture_key"));
    assert_eq!(saved["properties"]["datadog_site"], "datadoghq.com");
    assert_eq!(saved["properties"]["api_url"], format!("{origin}/intake"));
    assert_eq!(saved["properties"]["archive_trace_events"], true);
    assert_eq!(saved["confidential_note_events"], false);
    assert_eq!(saved["job_events"], true);
    assert_eq!(saved["pipeline_events"], true);
    assert_eq!(saved, api(&base, &endpoint, &owner, "GET", None, 200));
    let receive = || {
        Receipt::receive_at(
            &listener,
            "/intake?dd-api-key=fixture_key&env=qa%2B01&service=CI+service&tags=one%3A1%2C%22two%3A2%2C3%22",
        )
    };
    let respond = |mut receipt: Receipt, status: &str| {
        assert_eq!(receipt.headers["content-type"], "application/json");
        let body: Value = serde_json::from_slice(&receipt.body).unwrap();
        assert!(!body.to_string().contains("fixture_key"));
        assert!(!body.to_string().contains("log-only"));
        let header = receipt.headers["x-gitlab-event"].clone();
        let key = receipt.headers["idempotency-key"].clone();
        receipt.respond(status);
        (header, body, key)
    };

    let pipeline = post("pipeline", json!({"ref":"main"}));
    // Keep an actual delivery open until Runner has finished the job. A slow
    // Datadog intake must not block later events on the configuration row.
    let mut pending = Some(receive());
    let runner_request = |method: &str, route: &str, payload: Value, code: u16| {
        let file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        fs::write(file.path(), payload.to_string()).unwrap();
        let (status, response) = request(
            &base,
            route,
            &[
                "-X",
                method,
                "--json",
                &format!("@{}", file.path().display()),
            ],
        );
        assert_eq!(status, code);
        response
    };
    let job:Value=serde_json::from_str(&runner_request("POST","/api/v4/jobs/request",json!({"token":runner["token"],"system_id":"s_abcdef123456","info":{"name":"gitlab-runner","version":"19.6.0","platform":"linux","architecture":"amd64"}}),201)).unwrap();
    let job_path = format!("/api/v4/jobs/{}", job["id"]);
    let auth = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    fs::write(
        auth.path(),
        format!("JOB-TOKEN: {}\n", job["token"].as_str().unwrap()),
    )
    .unwrap();
    let (status, _) = request(
        &base,
        &format!("{job_path}/trace"),
        &[
            "-X",
            "PATCH",
            "-H",
            &format!("@{}", auth.path().display()),
            "-H",
            "Content-Range: 0-8",
            "--data-binary",
            "log-only",
        ],
    );
    assert_eq!(status, 202);
    runner_request(
        "PUT",
        &job_path,
        json!({"token":job["token"],"state":"success"}),
        200,
    );
    let mut archive = 0;
    let mut jobs = Vec::new();
    let mut pipelines = Vec::new();
    for _ in 0..15 {
        let (header, body, _) = respond(pending.take().unwrap_or_else(receive), "202 Accepted");
        assert!(!body.to_string().contains(job["token"].as_str().unwrap()));
        assert_eq!(body["project"]["id"], project["id"]);
        match header.as_str() {
            "Job Hook" => {
                assert_eq!(body["object_kind"], "build");
                assert_eq!(body["build_id"], job["id"]);
                jobs.push(body["build_status"].clone());
            }
            "Archive Trace Hook" => {
                archive += 1;
                assert_eq!(body["object_kind"], "archive_trace");
                assert_eq!(body["build_id"], job["id"]);
                assert_eq!(body["pipeline_id"], pipeline["id"]);
                let trace = format!("{path}/jobs/{}/trace", job["id"]);
                let url = url::Url::parse(body["trace_url"].as_str().unwrap()).unwrap();
                assert_eq!(url.path(), trace);
                assert!(
                    url.query().is_none() && url.username().is_empty() && url.password().is_none()
                );
                api(&base, &trace, &other, "GET", None, 404);
                let (status, text) = request(
                    &base,
                    &trace,
                    &["-H", &format!("@{}", owner.path().display())],
                );
                assert_eq!(status, 200);
                assert_eq!(text, "log-only");
            }
            "Pipeline Hook" => {
                assert_eq!(body["object_kind"], "pipeline");
                assert_eq!(body["object_attributes"]["id"], pipeline["id"]);
                pipelines.push(body["object_attributes"]["status"].clone());
                if body["object_attributes"]["status"] == "success" {
                    assert_eq!(body["builds"][0]["id"], job["id"]);
                    break;
                }
            }
            _ => panic!("unexpected Datadog event"),
        }
    }
    assert_eq!(archive, 1);
    for status in ["running", "success"] {
        assert!(jobs.contains(&json!(status)));
        assert!(pipelines.contains(&json!(status)));
    }

    settings["datadog_ci_visibility"] = json!(false);
    put(&settings, 400);
    settings["archive_trace_events"] = json!(false);
    let metadata = put(&settings, 200);
    assert_eq!(metadata["job_events"], false);
    assert_eq!(metadata["pipeline_events"], false);
    post("pipeline", json!({"ref":"main"}));
    let issue = post("issues", json!({"title":"Monitor"}));
    post(
        &format!("issues/{}/notes", issue["iid"]),
        json!({"body":"visible"}),
    );
    let (header, note, key) = respond(receive(), "503 Service Unavailable");
    assert_eq!(header, "Note Hook");
    assert_eq!(note["object_attributes"]["note"], "visible");
    let (_, _, retry_key) = respond(receive(), "429 Too Many Requests");
    assert_eq!(retry_key, key);
    api(&base, &endpoint, &owner, "DELETE", None, 204);
    let disabled = api(&base, &endpoint, &owner, "GET", None, 200);
    assert_eq!(disabled["active"], false);
    assert_eq!(disabled["properties"]["archive_trace_events"], false);
    std::thread::sleep(Duration::from_millis(4500));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
