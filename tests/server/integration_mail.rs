use super::{
    Postgres, checked,
    deploy_keys::{api, auth_for},
    serve, wait_for,
};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn integration_mail_is_per_recipient_and_stops_at_disabled_settings() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "mail-owner");
    let sendmail = root.path().join("capture");
    let mailbox = root.path().join("out");
    fs::create_dir(&mailbox).unwrap();
    fs::write(
        &sendmail,
        r#"#!/bin/sh
set -eu
[ "$*" = "-i -t" ]
cat > "$FORGE_TEST_MAIL/$$.tmp"
mv "$FORGE_TEST_MAIL/$$.tmp" "$FORGE_TEST_MAIL/$$.eml"
"#,
    )
    .unwrap();
    fs::set_permissions(&sendmail, fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = db.forge();
    command
        .env("FORGE_SENDMAIL", &sendmail)
        .env("FORGE_TEST_MAIL", &mailbox);
    let (_app, base) = serve(command, root.path());
    let mail = |count| {
        wait_for(30, "sendmail capture", || {
            let paths = fs::read_dir(&mailbox)
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|s| s == "eml"))
                .collect::<Vec<_>>();
            assert!(paths.len() <= count);
            (paths.len() == count).then(|| {
                paths
                    .iter()
                    .map(|p| fs::read_to_string(p).unwrap())
                    .collect::<Vec<_>>()
            })
        })
    };
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"mail","initialize_with_readme":true})),
        201,
    );
    let path = format!("/api/v4/projects/{}", project["id"]);
    let call = |sub: &str, method: &str, data: Option<Value>, code| {
        api(&base, &format!("{path}/{sub}"), &owner, method, data, code)
    };
    let configure =
        |slug: &str, fields| call(&format!("integrations/{slug}"), "PUT", Some(fields), 200);
    let file = |name: &str| {
        call(
            &format!("repository/files/{name}"),
            "POST",
            Some(json!({"branch":"main","content":"synthetic code","commit_message":name})),
            201,
        )
    };
    let push = "emails-on-push";
    let pipeline = "pipelines-email";
    let config = configure(
        push,
        json!({"recipients":"one@example.invalid ONE@example.invalid two@example.invalid"}),
    );
    assert_eq!(config["properties"]["branches_to_be_notified"], "all");
    file("shared.txt");
    let first = mail(2);
    for address in ["one@example.invalid", "two@example.invalid"] {
        let message = first
            .iter()
            .find(|m| m.contains(&format!("To: {address}\n")))
            .unwrap();
        assert_eq!(message.matches("@example.invalid").count(), 1);
        assert!(message.contains("shared.txt") && message.contains("+synthetic code"));
    }
    configure(
        push,
        json!({"recipients":"private@example.invalid","disable_diffs":true}),
    );
    file("hidden.txt");
    let second = mail(3);
    let hidden = second
        .iter()
        .find(|m| m.contains("To: private@example.invalid\n"))
        .unwrap();
    assert!(hidden.contains("hidden.txt"));
    assert!(!hidden.contains("synthetic code"));
    call("integrations/emails-on-push", "DELETE", None, 204);
    file("disabled.txt");
    let settings = configure(pipeline, json!({"recipients":"ci@example.invalid"}));
    assert_eq!(settings["properties"]["notify_only_broken_pipelines"], true);
    let tip = call("repository/commits/main", "GET", None, 200);
    let url = format!("statuses/{}", tip["id"].as_str().unwrap());
    for state in ["running", "success", "running", "failed"] {
        call(
            &url,
            "POST",
            Some(json!({"name":"test-job","ref":"main","state":state})),
            201,
        );
    }
    let final_mail = mail(4);
    let failed = final_mail
        .iter()
        .find(|m| m.contains("To: ci@example.invalid\n"))
        .unwrap();
    assert!(failed.contains("has failed") && failed.contains("test-job"));
    assert!(failed.contains("/-/pipelines/"));
    let sql = |query: &str| {
        checked(Command::new("psql").args([
            "-XqAt",
            "-v",
            "ON_ERROR_STOP=1",
            db.dsn.as_str(),
            "-c",
            query,
        ]))
    };
    sql(
        "CREATE FUNCTION postpone_email() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.available_at=now()+interval '1 hour'; RETURN NEW; END $$; CREATE TRIGGER hold_email BEFORE INSERT ON integration_deliveries FOR EACH ROW EXECUTE FUNCTION postpone_email()",
    );
    configure(push, json!({"recipients":"delayed@example.invalid"}));
    file("pending.txt");
    wait_for(15, "pending mail", || {
        (sql("SELECT count(*) FROM integration_deliveries") == b"1\n").then_some(())
    });
    call("integrations/emails-on-push", "DELETE", None, 204);
    assert_eq!(sql("SELECT count(*) FROM integration_deliveries"), b"0\n");
    mail(4);
}
