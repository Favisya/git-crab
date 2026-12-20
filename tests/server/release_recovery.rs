use super::{Postgres, checked, request, serve, wait_for};
use serde_json::{Value, json};
use std::{fs, process::Command, sync::mpsc, thread, time::Duration};

fn sql(db: &Postgres, statement: &str) -> String {
    String::from_utf8(checked(Command::new("psql").args([
        "-XAtq",
        "-v",
        "ON_ERROR_STOP=1",
        db.dsn.as_str(),
        "-c",
        statement,
    ])))
    .unwrap()
    .trim()
    .to_owned()
}

// Kill the HTTP process after Git publication, while PostgreSQL is committing
// the release: the interrupted request must not return, the persisted journal
// keeps the orphan pin visible, and a server restart retires exactly that pin
// while the visible tag survives. A safe retry recreates the release, and a
// second restart keeps the cleanup stable.
#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn killed_release_request_leaves_journal_and_orphan_pins_for_recovery() {
    let root = tempfile::Builder::new()
        .prefix("forge-release-recovery-")
        .tempdir()
        .unwrap();
    let root = root.path();
    let postgres = Postgres::start(root);
    let token =
        String::from_utf8(checked(postgres.forge().args(["create-user", "owner"]))).unwrap();
    let credential = root.join("owner-credential");
    fs::write(
        &credential,
        format!("Authorization: Bearer {}\n", token.trim()),
    )
    .unwrap();
    let credential = format!("@{}", credential.display());
    let (mut app, base) = serve(postgres.forge(), root);
    let (status, body) = request(
        &base,
        "/api/v4/projects",
        &[
            "--header",
            &credential,
            "--json",
            r#"{"name":"release","initialize_with_readme":true}"#,
        ],
    );
    assert_eq!(status, 201, "{body}");
    let project: Value = serde_json::from_str(&body).unwrap();
    let scope = format!("/api/v4/projects/{}", project["id"]);
    let (status, body) = request(
        &base,
        &format!("{scope}/releases"),
        &[
            "--header",
            &credential,
            "--json",
            r#"{"tag_name":"published","ref":"main"}"#,
        ],
    );
    assert_eq!(status, 201, "{body}");
    let bare = fs::read_dir(root.join("repos"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("git"))
        .expect("repository storage");
    let git_text = |args: &[&str]| -> String {
        let mut command = Command::new("git");
        command
            .args(["--git-dir", bare.to_str().unwrap()])
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0");
        String::from_utf8(checked(&mut command)).unwrap()
    };
    let pins = || -> Vec<String> {
        git_text(&[
            "for-each-ref",
            "--format=%(refname)",
            "refs/forge/releases/",
        ])
        .lines()
        .map(str::to_owned)
        .collect()
    };
    let sha = git_text(&["rev-parse", "main"]).trim().to_owned();
    let original = pins();
    assert_eq!(original.len(), 1);
    sql(
        &postgres,
        "CREATE FUNCTION pause_release() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(90); RETURN NEW; END; $$; CREATE CONSTRAINT TRIGGER release_gate AFTER INSERT ON project_releases DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION pause_release()",
    );
    // The release request runs in its own process so the test can watch it.
    let url = format!("{base}{scope}/releases");
    let payload =
        json!({"tag_name":"interrupted","ref":"main","tag_message":"First creation"}).to_string();
    let (tx, rx) = mpsc::channel();
    let request_credential = credential.clone();
    let call = thread::spawn(move || {
        let output = Command::new("curl")
            .args([
                "--silent",
                "--show-error",
                "--noproxy",
                "*",
                "--max-time",
                "25",
                "--header",
                &request_credential,
                "--json",
                &payload,
                &url,
            ])
            .output();
        let _ = tx.send(output);
    });
    // The tag and pin are published before COMMIT; the deferred trigger parks
    // the transaction while the journal row is already committed.
    let waiting = wait_for(20, "the release POST to reach its commit boundary", || {
        if let Ok(outcome) = rx.try_recv() {
            panic!("interrupted HTTP request returned before the commit boundary: {outcome:?}");
        }
        let pid = sql(
            &postgres,
            "SELECT pid FROM pg_stat_activity WHERE query='COMMIT' AND wait_event='PgSleep'",
        );
        (pins().len() == 2 && !pid.is_empty()).then_some(pid)
    });
    app.0.kill().unwrap();
    app.0.wait().unwrap();
    // Stop the pending database transaction as in a simultaneous DB interruption.
    assert_eq!(
        sql(
            &postgres,
            &format!("SELECT pg_terminate_backend({waiting})")
        ),
        "t"
    );
    let output = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the interrupted request never returns");
    let output = output.expect("curl runs");
    assert!(
        !output.status.success(),
        "interrupted HTTP request unexpectedly returned: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    call.join().unwrap();
    sql(
        &postgres,
        "DROP TRIGGER release_gate ON project_releases; DROP FUNCTION pause_release()",
    );
    assert_eq!(
        sql(&postgres, "SELECT count(*) FROM release_pin_journal"),
        "1"
    );
    assert_eq!(pins().len(), 2);
    drop(app);
    let (restart_app, base) = serve(postgres.forge(), root);
    let (status, body) = request(
        &base,
        &format!("{scope}/releases"),
        &["--header", &credential],
    );
    assert_eq!(status, 200, "{body}");
    let releases: Vec<Value> = serde_json::from_str(&body).unwrap();
    let tags: Vec<&str> = releases
        .iter()
        .map(|release| release["tag_name"].as_str().unwrap())
        .collect();
    assert_eq!(tags, ["published"]);
    assert_eq!(pins(), original);
    // The visible tag survives the orphan pin cleanup.
    let (status, body) = request(
        &base,
        &format!("{scope}/repository/tags/interrupted"),
        &["--header", &credential],
    );
    assert_eq!(status, 200, "{body}");
    let interrupted_tag: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(interrupted_tag["commit"]["id"], json!(sha));
    assert_eq!(
        sql(&postgres, "SELECT count(*) FROM release_pin_journal"),
        "0"
    );
    // A safe retry recreates the release for the surviving tag.
    let (status, body) = request(
        &base,
        &format!("{scope}/releases"),
        &[
            "--header",
            &credential,
            "--json",
            r#"{"tag_name":"interrupted"}"#,
        ],
    );
    assert_eq!(status, 201, "{body}");
    let retry: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(retry["commit"]["id"], json!(sha));
    let (status, body) = request(
        &base,
        &format!("{scope}/releases/published"),
        &["--header", &credential, "--request", "DELETE"],
    );
    assert_eq!(status, 200, "{body}");
    drop(restart_app);
    let (_app, base) = serve(postgres.forge(), root);
    assert_eq!(pins().len(), 1);
    let (status, body) = request(
        &base,
        &format!("{scope}/releases/interrupted"),
        &["--header", &credential],
    );
    assert_eq!(status, 200, "{body}");
    let interrupted: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(interrupted["commit"]["id"], json!(sha));
    // Deleting a release keeps its visible tag.
    let (status, body) = request(
        &base,
        &format!("{scope}/repository/tags/published"),
        &["--header", &credential],
    );
    assert_eq!(status, 200, "{body}");
    let published_tag: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(published_tag["name"], json!("published"));
}
