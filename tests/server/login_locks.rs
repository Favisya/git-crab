use super::{Postgres, checked, request, serve, wait_for};
use std::{fs, os::unix::fs::PermissionsExt, thread};

#[test]
#[ignore = "requires local PostgreSQL executables and curl"]
fn browser_login_lock_preserves_idle_sessions_and_consumes_mail_link_once() {
    let root = tempfile::Builder::new()
        .prefix("forge-login-lock-")
        .tempdir()
        .unwrap();
    let postgres = Postgres::start(root.path());
    checked(postgres.forge().args(["create-user", "locked-user"]));
    checked(
        postgres
            .forge()
            .args(["set-primary-email", "locked-user", "locked@example.test"]),
    );
    let password_file = root.path().join("password");
    // Generate the fixture credential at runtime.
    let password = uuid::Uuid::new_v4().simple().to_string();
    fs::write(&password_file, format!("{password}\n")).unwrap();
    checked(
        postgres
            .forge()
            .args(["set-password", "locked-user"])
            .stdin(fs::File::open(&password_file).unwrap()),
    );
    let mailer = root.path().join("sendmail");
    let mailbox = root.path().join("mailbox");
    fs::write(
        &mailer,
        "#!/bin/sh\numask 077\ncat > \"$FORGE_TEST_MAIL.tmp\" && mv \"$FORGE_TEST_MAIL.tmp\" \"$FORGE_TEST_MAIL\"\n",
    )
    .unwrap();
    fs::set_permissions(&mailer, fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = postgres.forge();
    command
        .env("FORGE_SENDMAIL", &mailer)
        .env("FORGE_TEST_MAIL", &mailbox);
    let (_app, base) = serve(command, root.path());

    let login = |jar: &str, password: &str| {
        let cookies = ["--cookie", jar, "--cookie-jar", jar];
        let (status, page) = request(&base, "/users/sign_in", &cookies);
        assert_eq!(status, 200);
        let token = page
            .split_once(r#"<meta name="csrf-token" content=""#)
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap();
        let mut options = cookies.to_vec();
        let origin = format!("Origin: {base}");
        let csrf = format!("authenticity_token={token}");
        let password = format!("user[password]={password}");
        options.extend([
            "--header",
            &origin,
            "--data-urlencode",
            &csrf,
            "--data-urlencode",
            "user[login]=locked-user",
            "--data-urlencode",
            &password,
        ]);
        request(&base, "/users/sign_in", &options)
    };
    let identity = |jar: &str| {
        request(
            &base,
            "/api/v4/user",
            &["--cookie", jar, "--cookie-jar", jar],
        )
        .0
    };
    let jar = |name| root.path().join(name).to_str().unwrap().to_owned();
    let used = jar("used");
    let idle = jar("idle");
    let failed = jar("failed");
    assert_eq!(login(&used, &password).0, 303);
    assert_eq!(login(&idle, &password).0, 303);
    assert_eq!(identity(&used), 200);
    assert_eq!(identity(&idle), 200);

    for attempt in 1..=10 {
        let (status, body) = login(&failed, "incorrect password");
        assert_eq!(status, 422, "attempt {attempt}");
        assert!(body.contains("Invalid login or password."));
    }
    assert_eq!(login(&failed, &password).0, 422);
    assert_eq!(identity(&used), 401);
    let link = wait_for(15, "account unlock instructions", || {
        let message = fs::read_to_string(&mailbox).ok()?;
        assert!(message.contains("To: locked@example.test\n"));
        assert!(message.contains("Subject: Unlock instructions\n"));
        message.lines().find_map(|line| {
            line.strip_prefix(&base)
                .filter(|path| path.starts_with("/users/unlock?unlock_token="))
                .map(str::to_owned)
        })
    });
    let mut statuses = thread::scope(|scope| {
        let unlock = || request(&base, &link, &[]).0;
        let first = scope.spawn(unlock);
        let second = scope.spawn(unlock);
        [first.join().unwrap(), second.join().unwrap()]
    });
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 302]);
    assert_eq!(identity(&used), 401);
    assert_eq!(identity(&idle), 200);
    assert_eq!(login(&failed, &password).0, 303);
}
