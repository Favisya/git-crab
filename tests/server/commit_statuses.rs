use super::{Postgres, checked, request, serve, wait_for};
use serde_json::{Value, json};
use std::io::Write;

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn commit_statuses_track_external_attempts_native_jobs_and_current_authority() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let postgres = Postgres::start(root);
    let account = |username| {
        let bytes = checked(postgres.forge().args(["create-user", username]));
        let token = std::str::from_utf8(&bytes).unwrap().trim();
        let mut file = tempfile::NamedTempFile::new_in(root).unwrap();
        writeln!(file, "Authorization: Bearer {token}").unwrap();
        let arg = format!("@{}", file.path().display());
        (file, arg)
    };
    let (_owner_file, owner) = account("owner");
    let (_dev_file, dev) = account("developer");
    let (_reporter_file, reporter) = account("reporter");
    let (_app, base) = serve(postgres.forge(), root);
    let api = |actor: &str, path: &str, data: Option<Value>, expected| {
        let mut args = Vec::new();
        if !actor.is_empty() {
            args.extend(["-H", actor]);
        }
        let body = data.map(|data| data.to_string());
        if let Some(data) = body.as_deref() {
            args.extend(["--json", data]);
        }
        let (status, response) = request(&base, path, &args);
        assert_eq!(status, expected, "{path} {response}");
        serde_json::from_str::<Value>(&response).unwrap_or(Value::Null)
    };
    let post = |path: &str, data| api(&owner, path, Some(data), 201);
    let project = post(
        "/api/v4/projects",
        json!({
            "name":"statuses","initialize_with_readme":true,"default_branch":"main","visibility":"public"
        }),
    );
    let scope = format!("/api/v4/projects/{}", project["id"]);
    for (actor, level) in [(&dev, 30), (&reporter, 20)] {
        let id = api(actor, "/api/v4/user", None, 200)["id"].clone();
        post(
            &format!("{scope}/members"),
            json!({"user_id":id,"access_level":level}),
        );
    }
    let sha = api(
        &owner,
        &format!("{scope}/repository/commits/main"),
        None,
        200,
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let statuses = format!("{scope}/repository/commits/{sha}/statuses");
    let submit = format!("{scope}/statuses/{sha}");
    let status = |actor: &str, data: Value, expected| api(actor, &submit, Some(data), expected);
    api("", &statuses, None, 401);
    api(
        &owner,
        &format!("{scope}/repository/commits/{}/statuses", "0".repeat(40)),
        None,
        404,
    );
    status("", json!({"state":"pending"}), 401);
    status(&reporter, json!({"state":"pending"}), 403);
    for reference in ["main", "refs/heads/main"] {
        status(&dev, json!({"ref":reference, "state":"pending"}), 403);
    }
    assert_eq!(
        api(&owner, &format!("{scope}/pipelines"), None, 200),
        json!([])
    );
    status(&owner, json!({"state":"invalid"}), 400);
    status(
        &owner,
        json!({"state":"success","target_url":"not-a-url"}),
        400,
    );
    assert_eq!(api(&owner, &statuses, None, 200), json!([]));
    let pending = status(&owner, json!({"state":"pending","context":"scan"}), 201);
    let id = pending["id"].clone();
    let pipe = pending["pipeline_id"].clone();
    let pipeline = format!("{scope}/pipelines/{pipe}");
    assert_eq!(pending["ref"], "main");
    assert_eq!(pending["name"], "scan");
    assert_eq!(pending["author"]["username"], "owner");
    assert!(pending["started_at"].is_null());
    let current = || api(&owner, &pipeline, None, 200);
    assert_eq!(current()["source"], "external");
    assert_eq!(current()["status"], "pending");
    assert_eq!(
        api(&owner, &format!("{pipeline}/jobs"), None, 200),
        json!([])
    );
    status(&owner, json!({"state":"pending","name":"scan"}), 400);
    let (code, body) = request(
        &base,
        &submit,
        &[
            "-H",
            &owner,
            "-d",
            "state=running&name=scan&description=build&coverage=87.5&target_url=https%3A%2F%2Fexample.invalid%2Fci",
        ],
    );
    assert_eq!(code, 201, "{body}");
    let running: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(running["id"], id);
    assert!(running["started_at"].is_string());
    assert_eq!(current()["status"], "running");
    let stages = format!("/api/ui/projects/{}/pipelines/{pipe}/stages", project["id"]);
    api("", &stages, None, 401);
    let graph = api(&owner, &stages, None, 200);
    let read_only = api(&reporter, &stages, None, 200);
    assert_eq!(read_only["can_manage"], false);
    assert_eq!(read_only["jobs"], graph["jobs"]);
    let external = &graph["jobs"][0];
    assert_eq!(external["external"], true);
    assert_eq!(external["playable"], false);
    assert_eq!(external["target_url"], "https://example.invalid/ci");
    assert_eq!(external["description"], "build");
    status(
        &owner,
        json!({"state":"success","name":"scan","target_url":"javascript:alert(1)"}),
        400,
    );
    assert_eq!(api(&owner, &stages, None, 200), graph);
    status(&owner, json!({"state":"running","name":"scan"}), 400);
    status(
        &owner,
        json!({"state":"success","name":"scan","pipeline_id":999999}),
        404,
    );
    let success = status(
        &owner,
        json!({"state":"success","name":"scan","pipeline_id":pipe}),
        201,
    );
    assert_eq!(success["id"], id);
    assert_eq!(success["description"], "build");
    assert_eq!(success["coverage"], 87.5);
    assert_eq!(success["target_url"], "https://example.invalid/ci");
    assert!(success["finished_at"].is_string());
    assert_eq!(current()["status"], "success");
    let retry = status(&owner, json!({"state":"failed","name":"scan"}), 201);
    assert_ne!(retry["id"], id);
    assert_eq!(retry["pipeline_id"], pipe);
    assert_eq!(current()["status"], "failed");
    assert_eq!(
        api(
            &owner,
            &format!("{scope}/repository/commits/{sha}"),
            None,
            200
        )["status"],
        "failed"
    );
    assert_eq!(api(&owner, &statuses, None, 200), json!([retry]));
    assert_eq!(
        api(
            &owner,
            &format!(
                "{statuses}?all=true&order_by=pipeline_id&sort=desc&ref=main&stage=external&name=scan&pipeline_id={pipe}"
            ),
            None,
            200
        ),
        json!([retry, success])
    );
    assert_eq!(
        api(
            &owner,
            &format!("{statuses}?all=true&per_page=1&page=2"),
            None,
            200
        ),
        json!([retry])
    );
    assert_eq!(
        api(&owner, &format!("{statuses}?stage=test"), None, 200),
        json!([])
    );
    for query in [
        "sort=other",
        "order_by=bad",
        "all=invalid",
        "pipeline_id=bad",
    ] {
        api(&owner, &format!("{statuses}?{query}"), None, 400);
    }
    let (code, response) = request(
        &base,
        &format!("{submit}?state=skipped&name=extra&ref=refs%2Fheads%2Fmain"),
        &["-H", &owner, "-X", "POST"],
    );
    assert_eq!(code, 201, "{response}");
    let qualified: Value = serde_json::from_str(&response).unwrap();
    assert_eq!(qualified["ref"], "refs/heads/main");
    assert_ne!(qualified["pipeline_id"], pipe);
    assert_eq!(qualified["status"], "skipped");
    assert!(qualified["finished_at"].is_null());
    status(
        &owner,
        json!({"state":"success","ref":"main","pipeline_id":qualified["pipeline_id"]}),
        404,
    );

    post(
        &format!("{scope}/repository/branches"),
        json!({"branch":"topic","ref":"main"}),
    );
    post(
        &format!("{scope}/repository/files/.gitlab-ci.yml"),
        json!({
            "branch":"topic","content":"native:\n  script: echo verified\n  when: manual\n","commit_message":"Add native job"
        }),
    );
    let tip = api(
        &owner,
        &format!("{scope}/repository/commits/topic"),
        None,
        200,
    );
    let topic = tip["id"].as_str().unwrap();
    let path = format!("{scope}/statuses/{topic}");
    let list = format!("{scope}/repository/commits/{topic}/statuses");
    let original = wait_for(15, "native pipeline created by the push", || {
        let rows = api(&reporter, &list, None, 200);
        rows.as_array()
            .is_some_and(|jobs| !jobs.is_empty())
            .then_some(rows)
    });
    assert_eq!(original[0]["name"], "native", "{original}");
    api(
        &dev,
        &path,
        Some(json!({"state":"success","name":"native","ref":"topic"})),
        400,
    );
    let added = api(
        &dev,
        &path,
        Some(json!({"state":"running","ref":"topic","name":"outside"})),
        201,
    );
    assert_eq!(added["pipeline_id"], original[0]["pipeline_id"]);
    assert_eq!(added["author"]["username"], "developer");
    let stages = format!(
        "/api/ui/projects/{}/pipelines/{}/stages",
        project["id"], added["pipeline_id"]
    );
    let graph = api(&owner, &stages, None, 200);
    let native = &graph["jobs"][0];
    assert_eq!(native["name"], "native");
    for key in ["external", "target_url", "description"] {
        assert!(native.get(key).is_none());
    }
    assert_eq!(graph["jobs"][1]["external"], true);
    if std::env::var_os("FORGE_STOCK_ASSETS_DIR").is_some() {
        // The CE status overlay looks up #favicon on both pages. A plain
        // rel="icon" is not sufficient and used to throw on the first update.
        for path in [
            format!("/owner/statuses/-/pipelines/{}", added["pipeline_id"]),
            format!("/owner/statuses/-/jobs/{}", original[0]["id"]),
        ] {
            let (code, html) = request(&base, &path, &["-H", &owner, "-H", "Accept: text/html"]);
            assert_eq!(code, 200, "{path}");
            let icons = html
                .split("<link ")
                .skip(1)
                .filter_map(|s| s.split_once('>').map(|(tag, _)| tag))
                .filter(|tag| tag.contains(r#"id="favicon""#) && tag.contains(r#"rel="icon""#));
            assert_eq!(icons.count(), 1, "{path}");
        }
    }
    let next = api(
        &owner,
        &path,
        Some(json!({"state":"success","ref":"topic","name":"outside"})),
        201,
    );
    assert_ne!(added["id"], next["id"]);
    assert_eq!(
        api(&owner, &format!("{list}?name=outside"), None, 200),
        json!([next])
    );
    assert_eq!(
        api(&owner, &format!("{list}?all=true&name=outside"), None, 200),
        json!([added, next])
    );
    let member = api(&dev, "/api/v4/user", None, 200);
    let (code, body) = request(
        &base,
        &format!("{scope}/members/{}", member["id"]),
        &[
            "-H",
            &owner,
            "-X",
            "PUT",
            "--json",
            r#"{"access_level":20}"#,
        ],
    );
    assert_eq!(code, 200, "{body}");
    api(
        &dev,
        &path,
        Some(json!({"state":"failed","ref":"topic","name":"outside"})),
        403,
    );
    checked(postgres.forge().args(["rotate-token", "developer"]));
    api(&dev, &list, None, 401);
    api(
        &dev,
        &path,
        Some(json!({"state":"failed","ref":"topic","name":"outside"})),
        401,
    );
    assert_eq!(
        api(&owner, &format!("{list}?name=outside"), None, 200),
        json!([next])
    );
}

#[tokio::test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
async fn commit_status_lock_timeout_is_a_retryable_conflict() {
    use super::deploy_keys::{api, auth_for};
    use sqlx::{Connection, PgConnection};

    let root = tempfile::tempdir().unwrap();
    let postgres = Postgres::start(root.path());
    let owner = auth_for(&postgres, "owner");
    let (_app, base) = serve(postgres.forge(), root.path());
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"contention","initialize_with_readme":true,"default_branch":"main"})),
        201,
    );
    let scope = format!("/api/v4/projects/{}", project["id"]);
    let head = api(
        &base,
        &format!("{scope}/repository/commits/main"),
        &owner,
        "GET",
        None,
        200,
    );
    let sha = head["id"].as_str().unwrap();
    let path = format!("{scope}/statuses/{sha}");
    let list = format!("{scope}/repository/commits/{sha}/statuses?all=true");
    let pending = api(
        &base,
        &path,
        &owner,
        "POST",
        Some(json!({"state":"pending"})),
        201,
    );

    let mut db = PgConnection::connect(postgres.dsn.as_str()).await.unwrap();
    let mut gate = db.begin().await.unwrap();
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended('ci-commit-status:' || project_id::text || ':' || sha,0))
         FROM ci_pipelines WHERE id=$1"
    )
    .bind(pending["pipeline_id"].as_i64().unwrap())
    .fetch_one(&mut *gate)
    .await
    .unwrap();

    let header = format!("@{}", owner.path().display());
    let update = || {
        request(
            &base,
            &path,
            &[
                "--max-time",
                "25",
                "-H",
                &header,
                "--json",
                r#"{"state":"running"}"#,
            ],
        )
    };
    let (code, body) = update();
    gate.rollback().await.unwrap();
    assert_eq!(code, 409, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["message"],
        "Another update to this commit status is in progress"
    );
    assert_eq!(
        api(&base, &list, &owner, "GET", None, 200),
        json!([pending])
    );

    // Two writers retry the same transition. Only one can advance this attempt.
    let mut codes = std::thread::scope(|scope| {
        let other = scope.spawn(update);
        [update().0, other.join().unwrap().0]
    });
    codes.sort_unstable();
    assert_eq!(codes, [201, 400]);
    let rows = api(&base, &list, &owner, "GET", None, 200);
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["id"], pending["id"]);
    assert_eq!(rows[0]["status"], "running");
}
