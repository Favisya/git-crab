use super::{Postgres, TestProcess, checked, request, serve, wait_for};
use serde_json::{Value, json};
use std::{fs, process::Command, thread, time::Duration};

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

// Interrupt a multi-release import after all Git pins are published and start
// serve during the import: the importer owns the staging lock while its
// COMMIT is open, orphan pins retire on server start, and the offline retry
// completes afterwards.
#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn interrupted_release_import_retires_orphan_pins_on_concurrent_server_start() {
    let root = tempfile::Builder::new()
        .prefix("forge-release-import-crash-")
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
    let (project_app, base) = serve(postgres.forge(), root);
    let (status, body) = request(
        &base,
        "/api/v4/projects",
        &[
            "--header",
            &credential,
            "--json",
            r#"{"name":"export","initialize_with_readme":true}"#,
        ],
    );
    assert_eq!(status, 201, "{body}");
    let project: Value = serde_json::from_str(&body).unwrap();
    let (status, body) = request(
        &base,
        &format!("/api/v4/projects/{}/releases", project["id"]),
        &[
            "--header",
            &credential,
            "--json",
            r#"{"tag_name":"existing","ref":"main"}"#,
        ],
    );
    assert_eq!(status, 201, "{body}");
    drop(project_app);
    let bare = fs::read_dir(root.join("repos"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("git"))
        .expect("repository storage");
    let git = |args: &[&str]| -> Vec<u8> {
        let mut command = Command::new("git");
        command
            .args(["--git-dir", bare.to_str().unwrap()])
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0");
        checked(&mut command)
    };
    let pins = || -> Vec<String> {
        String::from_utf8(git(&[
            "for-each-ref",
            "--format=%(refname)",
            "refs/forge/releases/",
        ]))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
    };
    let sha = String::from_utf8(git(&["rev-parse", "main"])).unwrap();
    let sha = sha.trim().to_owned();
    let users = root.join("users.tsv");
    fs::write(&users, "24\towner\n").unwrap();
    let row = |tag: &str| {
        json!({
            "project_id": 31,
            "author_id": 24,
            "sha": sha,
            "created_at": "2021-01-01T00:00:00Z",
            "updated_at": "2021-01-01T00:00:00Z",
            "tag": tag,
        })
    };
    let source = root.join("releases.ndjson");
    fs::write(&source, format!("{}\n{}\n", row("first"), row("next"))).unwrap();
    let import_command = || {
        let mut command = postgres.forge();
        command
            .args([
                "import-releases",
                "--owner",
                "owner",
                "--name",
                "export",
                "--source-project",
                "31",
                "--source",
                source.to_str().unwrap(),
                "--users",
                users.to_str().unwrap(),
                "--repos",
            ])
            .arg(root.join("repos"));
        command
    };
    let original = pins();
    sql(
        &postgres,
        "CREATE FUNCTION delay_import() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(90); RETURN NEW; END; $$; CREATE CONSTRAINT TRIGGER import_gate AFTER INSERT ON gitlab_release_imports DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION delay_import()",
    );
    let import_log = root.join("import.log");
    let mut interrupted = import_command();
    let mut importer = TestProcess::start(&mut interrupted, &import_log);
    // The pins are published before COMMIT; the deferred trigger holds the
    // transaction open while the journal rows are already committed.
    let waiting = wait_for(20, "the importer to pause at COMMIT", || {
        assert!(
            importer.0.try_wait().unwrap().is_none(),
            "{}",
            fs::read_to_string(&import_log).unwrap()
        );
        let pid = sql(
            &postgres,
            "SELECT pid FROM pg_stat_activity WHERE query='COMMIT' AND wait_event='PgSleep'",
        );
        (pins().len() == 3 && !pid.is_empty()).then_some(pid)
    });
    let app_log = root.join("concurrent-server.log");
    let mut app_command = postgres.forge();
    app_command
        .args(["serve", "--listen", "127.0.0.1:0", "--repos"])
        .arg(root.join("repos"));
    let mut server = TestProcess::start(&mut app_command, &app_log);
    // While the old transaction is active, the importer owns the shared
    // staging lock and the server cannot finish starting.
    thread::sleep(Duration::from_millis(250));
    assert!(server.0.try_wait().unwrap().is_none());
    assert!(
        !fs::read_to_string(&app_log)
            .unwrap()
            .contains("Listening on")
    );
    assert_eq!(
        sql(&postgres, "SELECT count(*) FROM release_pin_journal"),
        "2"
    );
    assert_ne!(pins(), original);
    importer.0.kill().unwrap();
    importer.0.wait().unwrap();
    // The sleeping COMMIT backend outlives the killed client; end it explicitly.
    assert_eq!(
        sql(
            &postgres,
            &format!("SELECT pg_terminate_backend({waiting})")
        ),
        "t"
    );
    sql(
        &postgres,
        "DROP TRIGGER import_gate ON gitlab_release_imports; DROP FUNCTION delay_import()",
    );
    wait_for(20, "the concurrent server to finish recovery", || {
        assert!(
            server.0.try_wait().unwrap().is_none(),
            "{}",
            fs::read_to_string(&app_log).unwrap()
        );
        fs::read_to_string(&app_log)
            .unwrap()
            .contains("Listening on")
            .then_some(())
    });
    assert_eq!(
        sql(&postgres, "SELECT count(*) FROM release_pin_journal"),
        "0"
    );
    assert_eq!(pins(), original);
    assert_eq!(
        sql(&postgres, "SELECT count(*) FROM gitlab_release_imports"),
        "0"
    );
    drop(server);
    let retry = String::from_utf8(checked(&mut import_command())).unwrap();
    assert!(retry.contains("2 releases imported"), "{retry}");
    let (_app, base) = serve(postgres.forge(), root);
    let (status, body) = request(
        &base,
        &format!("/api/v4/projects/{}/releases", project["id"]),
        &["--header", &credential],
    );
    assert_eq!(status, 200, "{body}");
    let releases: Vec<Value> = serde_json::from_str(&body).unwrap();
    let mut tags: Vec<&str> = releases
        .iter()
        .map(|release| release["tag_name"].as_str().unwrap())
        .collect();
    tags.sort_unstable();
    assert_eq!(tags, ["existing", "first", "next"]);
    assert_eq!(pins().len(), 3);
}
