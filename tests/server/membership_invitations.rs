use super::{Postgres, checked, request, serve, wait_for};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn private_invites_grant_only_the_named_recipient() {
    let root = tempfile::tempdir().unwrap();
    let postgres = Postgres::start(root.path());
    let owner =
        String::from_utf8(checked(postgres.forge().args(["create-user", "owner"]))).unwrap();
    let other =
        String::from_utf8(checked(postgres.forge().args(["create-user", "other"]))).unwrap();
    let bearer = |token: &str| format!("Authorization: Bearer {}", token.trim());
    let owner = bearer(&owner);
    let other = bearer(&other);
    let psql = |statement: &str| {
        checked(Command::new("psql").args([
            "-Xq",
            "-v",
            "ON_ERROR_STOP=1",
            postgres.dsn.as_str(),
            "-c",
            statement,
        ]))
    };
    let mailer = root.path().join("mail-transport");
    let mailbox = root.path().join("mailbox");
    fs::write(&mailer, "#!/bin/sh\ncat > \"$FORGE_TEST_MAIL.tmp\" && mv \"$FORGE_TEST_MAIL.tmp\" \"$FORGE_TEST_MAIL\"\n").unwrap();
    fs::set_permissions(&mailer, fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = postgres.forge();
    command
        .env("FORGE_SENDMAIL", &mailer)
        .env("FORGE_TEST_MAIL", &mailbox);
    let (_app, base) = serve(command, root.path());
    let call = |method: &str, path: &str, auth: &str, value: Option<Value>| {
        let body = value.map(|value| value.to_string());
        let mut args = vec!["--request", method, "--header", auth];
        if let Some(body) = &body {
            args.extend(["--json", body]);
        }
        let (status, body) = request(&base, &format!("/api/v4{path}"), &args);
        (
            status,
            serde_json::from_str::<Value>(&body).unwrap_or(Value::Null),
        )
    };
    let (status, group) = call(
        "POST",
        "/groups",
        &owner,
        Some(json!({"path":"private-invites","name":"Private Invites"})),
    );
    assert_eq!(status, 201);
    let group = format!("/groups/{}", group["id"]);
    let invitations = format!("{group}/invitations");
    let recipient = "recipient@example.test";
    let grant = Some(json!({"email":recipient,"access_level":20}));
    assert_eq!(call("POST", &invitations, &other, grant.clone()).0, 404);
    assert_eq!(
        call("POST", &invitations, &owner, grant),
        (201, json!({"status":"success"}))
    );
    assert_eq!(call("GET", &invitations, &other, None).0, 404);
    let (status, pending) = call("GET", &invitations, &owner, None);
    assert_eq!(status, 200);
    assert_eq!(pending[0]["invite_email"], recipient);
    let invite = wait_for(15, "invitation to reach test mailbox", || {
        let message = fs::read_to_string(&mailbox).ok()?;
        let link = message.lines().find(|line| line.starts_with(&base))?;
        let url = url::Url::parse(link).ok()?;
        Some(url.path().to_owned())
    });
    let token = invite.rsplit('/').next().unwrap();
    let (status, redirect) = request(&base, &invite, &["--include"]);
    assert_eq!(status, 302);
    assert!(redirect.contains("/users/sign_up?invite_email=recipient%40example.test"));
    assert!(
        pending[0]["invite_token"]
            .as_str()
            .is_some_and(|digest| digest != token)
    );
    let digest_only = format!(
        "/-/invites/{}",
        pending[0]["invite_token"].as_str().unwrap()
    );

    let recipient_auth =
        String::from_utf8(checked(postgres.forge().args(["create-user", "recipient"]))).unwrap();
    let recipient_auth = bearer(&recipient_auth);
    let wrong = "1".repeat(64);
    let right = "2".repeat(64);
    psql(&format!(
        "UPDATE accounts SET primary_email='recipient@example.test' WHERE username='recipient';
         INSERT INTO browser_sessions(digest,username,expires_at) VALUES
         (decode('{:x}','hex'),'other',now() + interval '1 hour'),
         (decode('{:x}','hex'),'recipient',now() + interval '1 hour');",
        Sha256::digest(wrong.as_bytes()),
        Sha256::digest(right.as_bytes()),
    ));
    let wrong = format!("forge_session={wrong}");
    let right = format!("forge_session={right}");
    assert_eq!(call("GET", &group, &recipient_auth, None).0, 404);
    assert_eq!(request(&base, &invite, &["--cookie", &wrong]).0, 404);
    assert_eq!(request(&base, &digest_only, &["--cookie", &right]).0, 404);
    assert_eq!(
        request(&base, &invite, &["--head", "--cookie", &right]).0,
        405
    );
    assert_eq!(call("GET", &group, &recipient_auth, None).0, 404);
    assert_eq!(request(&base, &invite, &["--cookie", &right]).0, 303);
    assert_eq!(call("GET", &group, &recipient_auth, None).0, 200);
    assert_eq!(request(&base, &invite, &["--cookie", &right]).0, 404);
    assert_eq!(call("GET", &invitations, &owner, None), (200, json!([])));
    let member = call("GET", "/user", &recipient_auth, None).1["id"]
        .as_i64()
        .unwrap();
    let membership = format!("{group}/members/{member}");
    assert_eq!(call("GET", &membership, &owner, None).1["access_level"], 20);
    assert_eq!(call("DELETE", &membership, &owner, None).0, 204);
    assert_eq!(call("GET", &group, &recipient_auth, None).0, 404);
}
