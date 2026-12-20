use super::{
    Postgres, checked,
    deploy_keys::{api, auth_for},
    integration_commands::{body, field, login},
    request, serve, wait_for,
    webhook_queue::Receipt,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{collections::BTreeSet, io::ErrorKind, net::TcpListener, process::Command};
use uuid::Uuid;

fn event_ids(page: &str, root: &str) -> BTreeSet<i64> {
    page.split(&format!("{root}/hook_logs/"))
        .skip(1)
        .filter_map(|s| s.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .collect()
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn jenkins_history_reports_attempts_and_revokes_resend_with_the_destination() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "owner");
    let _peer = auth_for(&db, "outsider");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut server = db.forge();
    server
        .env("FORGE_WEBHOOK_LOCAL_ORIGINS", &origin)
        .env("FORGE_SENDMAIL", "/bin/false")
        .env_remove("FORGE_PUBLIC_URL");
    let (_app, base) = serve(server, root.path());
    let signed = root.path().join("owner.jar");
    let other = root.path().join("outsider.jar");
    let signed = signed.to_str().unwrap();
    let other = other.to_str().unwrap();
    login(&db, &base, "owner", signed);
    login(&db, &base, "outsider", other);
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({
            "name":"history","initialize_with_readme":true,"visibility":"private"
        })),
        201,
    );
    let api_path = format!("/api/v4/projects/{}", project["id"]);
    let settings = format!("{api_path}/integrations/jenkins");
    let service = "/owner/history/-/settings/integrations/jenkins";
    let edit = format!("{service}/edit");
    let details = |id: i64| format!("{service}/hook_logs/{id}");
    let password = Uuid::new_v4().simple().to_string();
    let encoded = STANDARD.encode(format!("builder:{password}"));
    let redacted = |value: &str| {
        assert!(!value.contains(&password));
        assert!(!value.contains(&encoded));
    };
    let configure = |path: &str| {
        let endpoint = format!("{origin}/{path}");
        let form = body(&[
            ("jenkins_url", &endpoint),
            ("project_name", "smoke"),
            ("username", "builder"),
            ("password", &password),
            ("push_events", "true"),
        ]);
        let (status, reply) = request(
            &base,
            &settings,
            &[
                "-X",
                "PUT",
                "-H",
                &format!("@{}", owner.path().display()),
                "--data-binary",
                &format!("@{}", form.path().display()),
            ],
        );
        assert_eq!(status, 200);
        redacted(&reply);
    };
    let push = |file: &str| {
        api(
            &base,
            &format!("{api_path}/repository/files/{file}"),
            &owner,
            "POST",
            Some(
                json!({"branch":"main","content":"Synthetic history","commit_message":format!("Add {file}")}),
            ),
            201,
        );
    };
    let receive = |path: &str, status: &str| {
        let mut delivery = Receipt::receive_at(&listener, &format!("/{path}/project/smoke"));
        assert_eq!(delivery.headers["x-gitlab-event"], "Push Hook");
        assert!(delivery.headers["authorization"] == format!("Basic {encoded}"));
        let payload: Value = serde_json::from_slice(&delivery.body).unwrap();
        assert_eq!(payload["project"]["id"], project["id"]);
        redacted(&payload.to_string());
        delivery.respond(status);
        (payload, delivery.headers["idempotency-key"].clone())
    };
    let get = |url: &str, jar: &str, status: u16| {
        let (code, page) = request(&base, url, &["--cookie", jar, "-H", "Accept: text/html"]);
        assert_eq!(code, status, "GET {url}");
        redacted(&page);
        page
    };
    let history = |count: usize| {
        wait_for(15, "completed Jenkins deliveries", || {
            let page = get(&edit, signed, 200);
            assert!(page.contains("Recent events"));
            let ids = event_ids(&page, service);
            (ids.len() == count).then_some((page, ids))
        })
    };
    let retry = |id: i64, jar: &str, source: &str, csrf: &str| {
        let token = if csrf.is_empty() {
            body(&[])
        } else {
            body(&[("authenticity_token", csrf)])
        };
        let (status, response) = request(
            &base,
            &format!("{}/retry", details(id)),
            &[
                "--cookie",
                jar,
                "-i",
                "-H",
                "Accept: text/html",
                "-H",
                &format!("Origin: {source}"),
                "--data-binary",
                &format!("@{}", token.path().display()),
            ],
        );
        redacted(&response);
        if matches!(status, 302 | 303) {
            let next = response
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("location").then(|| value.trim())
                })
                .expect("redirect after resend");
            assert_eq!(next, format!("{edit}?notice=resent"));
        }
        status
    };
    let sql = |statement: &str| {
        checked(Command::new("psql").args(["-X", "-d", db.dsn.as_str(), "-Anqt", "-c", statement]))
    };
    let log_storage = || {
        let bytes = sql("SELECT row_to_json(h)::text FROM integration_hook_logs h");
        let stored = std::str::from_utf8(&bytes).unwrap();
        assert!(!stored.trim().is_empty());
        redacted(stored);
        assert!(!stored.contains(&origin));
        assert!(!stored.to_ascii_lowercase().contains("authorization"));
    };

    configure("first");
    let index = "/owner/history/-/settings/integrations";
    let active = get(index, signed, 200);
    assert!(active.contains("Jenkins") && active.contains(&edit));
    redacted(&active);
    get(index, other, 404);
    push("initial.txt");
    let original = receive("first", "503 Service Unavailable");
    assert!(receive("first", "200 OK") == original);
    let (page, ids) = history(2);
    assert!(page.contains("Attempt 1") && page.contains("Attempt 2"));
    let badge = |status| format!(r#"<span class="gl-badge-content">{status}</span>"#);
    assert!(page.contains(&badge(503)) && page.contains(&badge(200)));
    assert!(!page.contains(&origin));
    log_storage();
    let latest = *ids.last().unwrap();
    let first = *ids.first().unwrap();
    let failed = get(&details(first), signed, 200);
    assert!(failed.contains("Attempt 1") && failed.contains(&badge(503)));
    let delivered = get(&details(latest), signed, 200);
    assert!(delivered.contains("Attempt 2") && delivered.contains(&badge(200)));
    assert!(failed.contains("Request details") && failed.contains("Resend Request"));
    assert!(failed.contains("Only request metadata is shown."));
    assert!(!failed.contains(&origin));
    assert!(failed.contains(&format!("{}/retry", details(first))));
    let csrf = field(&failed, r#"name="authenticity_token" value=""#);
    get(&edit, other, 404);
    get(&details(first), other, 404);
    assert_eq!(retry(first, signed, "https://other.invalid", csrf), 403);
    assert_eq!(retry(first, signed, &base, "invalid"), 422);
    assert_eq!(retry(first, signed, &base, ""), 422);
    assert_eq!(retry(first, other, &base, csrf), 404);
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    assert!(matches!(retry(first, signed, &base, csrf), 302 | 303));
    assert!(receive("first", "200 OK") == original);
    let (_, resent) = history(3);
    assert!(resent.is_superset(&ids));
    let manual = *resent.difference(&ids).next().unwrap();
    let replay = get(&details(manual), signed, 200);
    assert!(replay.contains("Attempt 1") && replay.contains(&badge(200)));
    // Both automatic retries and manual resends keep the original idempotency
    // key. Only the manual requests consume the per-user resend allowance.
    for _ in 1..5 {
        assert!(matches!(retry(first, signed, &base, csrf), 302 | 303));
        assert!(receive("first", "200 OK") == original);
    }
    assert_eq!(retry(first, signed, &base, csrf), 429);
    history(7);
    sql("UPDATE project_webhook_resend_limits SET window_started=now()-interval '61 seconds'");
    for i in 0..14 {
        push(&format!("page-{i}.txt"));
        let (_, key) = receive("first", "200 OK");
        assert_ne!(key, original.1);
    }
    let front = wait_for(15, "the second history page", || {
        let page = get(&edit, signed, 200);
        page.contains("?page=2\">Next")
            .then_some(event_ids(&page, service))
    });
    assert_eq!(front.len(), 20);
    assert!(!front.contains(&first));
    let second = get(&format!("{edit}?page=2"), signed, 200);
    assert!(second.contains("?page=1\">Previous"));
    assert_eq!(event_ids(&second, service), BTreeSet::from([first]));
    sql(&format!(
        "UPDATE integration_hook_logs SET created_at=now()-interval '8 days' WHERE id={first}"
    ));
    assert!(!get(&edit, signed, 200).contains("?page=2\">Next"));
    get(&details(first), signed, 404);
    assert_eq!(retry(first, signed, &base, csrf), 404);
    log_storage();

    configure("second");
    let empty = get(&edit, signed, 200);
    assert!(empty.contains("No webhook events") && event_ids(&empty, service).is_empty());
    for id in resent {
        get(&details(id), signed, 404);
    }
    assert_eq!(retry(manual, signed, &base, csrf), 404);
    push("updated.txt");
    let next = receive("second", "200 OK");
    assert!(next != original);
    let (_, current) = history(1);
    let current = *current.first().unwrap();
    let current_page = get(&details(current), signed, 200);
    let current_token = field(&current_page, r#"name="authenticity_token" value=""#);
    api(&base, &settings, &owner, "DELETE", None, 204);
    assert!(event_ids(&get(&edit, signed, 200), service).is_empty());
    get(&details(current), signed, 404);
    assert_eq!(retry(current, signed, &base, current_token), 404);
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}
