use super::{Postgres, TestProcess, checked, request, serve, wait_for};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{fs, io::Write, path::Path, process::Command};

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn push_recovery_distinguishes_aborted_and_published_refs() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let pg = Postgres::start(root);
    let account = |name| {
        let token = checked(pg.forge().args(["create-user", name]));
        let token = std::str::from_utf8(&token).unwrap().trim();
        let basic = STANDARD.encode(format!("{name}:{token}"));
        let mut config = tempfile::NamedTempFile::new_in(root).unwrap();
        writeln!(config, "[http]\nextraHeader = Authorization: Basic {basic}").unwrap();
        let mut headers = tempfile::NamedTempFile::new_in(root).unwrap();
        writeln!(headers, "Authorization: Basic {basic}").unwrap();
        let header_argument = format!("@{}", headers.path().display());
        (config, headers, header_argument)
    };
    let (owner, _owner_headers, owner_header) = account("owner");
    let (writer, _writer_headers, _) = account("writer");
    let (app, base) = serve(pg.forge(), root);
    assert_eq!(
        request(
            &base,
            "/api/projects",
            &["-H", &owner_header, "--json", r#"{"name":"receipt"}"#]
        )
        .0,
        201
    );
    assert_eq!(
        request(
            &base,
            "/api/projects/owner/receipt/members/writer",
            &[
                "-H",
                &owner_header,
                "-X",
                "PUT",
                "--json",
                r#"{"role":"writer"}"#
            ]
        )
        .0,
        204
    );
    let repo = fs::read_dir(root.join("repos"))
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "git"))
        .unwrap();
    let local = root.join("client");
    checked(Command::new("git").args(["init", "-b", "main"]).arg(&local));
    checked(Command::new("git").current_dir(&local).args([
        "-c",
        "user.name=Receipt",
        "-c",
        "user.email=receipt@example.invalid",
        "commit",
        "--allow-empty",
        "-m",
        "Durable receipt",
    ]));
    let url = format!("{base}/owner/receipt.git");
    let push = |config: &Path, branch: &str| {
        Command::new("git")
            .current_dir(&local)
            .env("GIT_CONFIG_GLOBAL", config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["push", &url, &format!("HEAD:refs/heads/{branch}")])
            .output()
            .unwrap()
    };
    assert!(push(owner.path(), "main").status.success());
    assert!(push(owner.path(), "refs/heads/feature").status.success());
    checked(Command::new("git").arg("--git-dir").arg(&repo).args([
        "config",
        "--add",
        "transfer.hideRefs",
        "refs/heads/refs/heads/feature",
    ]));
    let sql = |statement| {
        checked(Command::new("psql").args([
            "-XAt",
            "-v",
            "ON_ERROR_STOP=1",
            pg.dsn.as_str(),
            "-c",
            statement,
        ]))
    };
    wait_for(15, "the baseline events", || {
        (sql("SELECT count(*) FROM push_events") == b"2\n").then_some(())
    });

    let hooks = root.join("repos/.forge-hooks");
    let reference_hook = hooks.join("reference-transaction");
    let original = fs::read(&reference_hook).unwrap();
    fs::write(&reference_hook, b"#!/bin/sh\nif [ \"$1\" = prepared ]; then\n  \"${FORGE_EXECUTABLE:?}\" internal-reference-transaction \"$@\" || exit $?\n  touch forge-test-prepared\n  exit 97\nfi\ncat >/dev/null\n").unwrap();
    let aborted = push(owner.path(), "feature");
    assert!(!aborted.status.success());
    assert!(repo.join("forge-test-prepared").exists());
    assert!(!repo.join("refs/heads/feature").exists());
    assert_eq!(
        sql("SELECT count(*) FROM push_events WHERE branch='feature'"),
        b"0\n"
    );

    fs::write(&reference_hook, original).unwrap();
    fs::write(
        hooks.join("post-receive"),
        b"#!/bin/sh\ncat >/dev/null\nexit 97\n",
    )
    .unwrap();
    let lock_log = root.join("lock.log");
    let lock = TestProcess::start(
        Command::new("psql").args([
            "-XAt",
            "-v",
            "ON_ERROR_STOP=1",
            pg.dsn.as_str(),
            "-c",
            "BEGIN; LOCK TABLE push_events IN SHARE MODE; SELECT pg_sleep(60)",
        ]),
        &lock_log,
    );
    wait_for(10, "the PostgreSQL receipt lock", || {
        (sql("SELECT count(*) FROM pg_locks WHERE relation='push_events'::regclass AND mode='ShareLock' AND granted") == b"1\n").then_some(())
    });
    let published = push(writer.path(), "feature");
    assert!(
        published.status.success(),
        "{}",
        String::from_utf8_lossy(&published.stderr)
    );
    assert!(repo.join("refs/heads/feature").is_file());
    assert_eq!(
        sql("SELECT count(*) FROM push_events WHERE branch='feature'"),
        b"0\n"
    );
    drop(app);
    drop(lock);
    // Killing psql disconnects its backend once the query attempts to send a result.
    sql(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE pid<>pg_backend_pid() AND query LIKE 'BEGIN; LOCK TABLE push_events IN SHARE MODE;%'",
    );

    for _ in 0..2 {
        let (_app, _) = serve(pg.forge(), root);
        assert_eq!(
            sql("SELECT actor FROM push_events WHERE branch='feature'"),
            b"writer\n"
        );
        assert!(repo.join("refs/heads/feature").is_file());
        checked(
            Command::new("git")
                .arg("--git-dir")
                .arg(&repo)
                .args(["fsck", "--full", "--strict"]),
        );
    }
}
