use super::{Postgres, checked, request, serve};
use chrono::Utc;
use data_encoding::BASE32_NOPAD;
use ring::hmac;
use std::{
    io::{Seek, Write},
    path::Path,
    sync::Barrier,
    thread,
};

const LOGIN: &str = "/users/sign_in";
const PROFILE: &str = "/-/profile/two_factor_auth";
const PASSWORD: &str = "fixture-password-for-mfa-session";

fn csrf(page: &str) -> &str {
    page.split_once(r#"name="authenticity_token" value=""#)
        .or_else(|| page.split_once(r#"name="csrf-token" content=""#))
        .expect("page contains an authenticity token")
        .1
        .split('"')
        .next()
        .unwrap()
}

fn post(base: &str, path: &str, jar: &str, values: &[(&str, &str)]) -> (u16, String) {
    let mut body = tempfile::NamedTempFile::new().unwrap();
    let encoded = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(values)
        .finish();
    body.write_all(encoded.as_bytes()).unwrap();
    request(
        base,
        path,
        &[
            "--cookie",
            jar,
            "--cookie-jar",
            jar,
            "--header",
            &format!("Origin: {base}"),
            "--header",
            "Content-Type: application/x-www-form-urlencoded",
            "--data-binary",
            &format!("@{}", body.path().display()),
        ],
    )
}

fn start(base: &str, root: &Path, device: &str) -> (String, u16, String) {
    let jar = root.join(device).to_str().unwrap().to_owned();
    let (status, page) = request(base, LOGIN, &["--cookie-jar", &jar]);
    assert_eq!(status, 200);
    let (status, page) = post(
        base,
        LOGIN,
        &jar,
        &[
            ("authenticity_token", csrf(&page)),
            ("user[login]", "alice"),
            ("user[password]", PASSWORD),
        ],
    );
    (jar, status, page)
}

fn read_identity(base: &str, jar: &str) -> u16 {
    request(base, "/api/v4/user", &["--cookie", jar]).0
}

fn provision_alice(postgres: &Postgres) -> String {
    let token =
        String::from_utf8(checked(postgres.forge().args(["create-user", "alice"]))).unwrap();
    checked(
        postgres
            .forge()
            .args(["set-primary-email", "alice", "alice@example.test"]),
    );
    let mut password = tempfile::tempfile().unwrap();
    writeln!(password, "{PASSWORD}").unwrap();
    password.rewind().unwrap();
    checked(
        postgres
            .forge()
            .args(["set-password", "alice"])
            .stdin(password),
    );
    token
}

#[test]
#[ignore = "requires local PostgreSQL executables and curl"]
fn group_mfa_blocks_browser_api_without_requesting_basic_authentication() {
    let root = tempfile::tempdir().unwrap();
    let postgres = Postgres::start(root.path());
    let token = provision_alice(&postgres);
    let mut auth = tempfile::NamedTempFile::new().unwrap();
    writeln!(auth, "Authorization: Bearer {}", token.trim()).unwrap();
    let authorization = format!("@{}", auth.path().display());
    let (_app, base) = serve(postgres.forge(), root.path());
    let (jar, status, _) = start(&base, root.path(), "browser");
    assert_eq!(status, 303);
    let (status, _) = request(
        &base,
        "/api/v4/groups",
        &[
            "--header",
            &authorization,
            "--json",
            r#"{"name":"policy","path":"policy","require_two_factor_authentication":true}"#,
        ],
    );
    assert_eq!(status, 201);

    let (status, html_response) = request(
        &base,
        "/groups/policy",
        &[
            "--include",
            "--cookie",
            &jar,
            "--header",
            "Accept: text/html",
        ],
    );
    assert_eq!(status, 302);
    assert!(
        html_response
            .to_ascii_lowercase()
            .contains("location: /-/profile/two_factor_auth")
    );
    let (status, api_response) = request(
        &base,
        "/api/graphql",
        &[
            "--include",
            "--cookie",
            &jar,
            "--header",
            &format!("Origin: {base}"),
            "--json",
            r#"{"query":"{ currentUser { username } }"}"#,
        ],
    );
    assert_eq!(status, 401);
    assert!(
        !api_response
            .to_ascii_lowercase()
            .contains("www-authenticate:")
    );
    assert_eq!(
        request(&base, "/api/v4/user", &["--header", &authorization]).0,
        200
    );
}

#[test]
#[ignore = "requires local PostgreSQL executables and curl"]
fn concurrent_recovery_code_redemption_creates_only_one_browser_session() {
    let root = tempfile::tempdir().unwrap();
    let postgres = Postgres::start(root.path());
    provision_alice(&postgres);
    let (_app, base) = serve(postgres.forge(), root.path());
    let (owner, status, _) = start(&base, root.path(), "authorizing-device");
    assert_eq!(status, 303);
    let (status, page) = request(&base, PROFILE, &["--cookie", &owner]);
    assert_eq!(status, 200);
    let secret = page
        .split_once(r#"class="two-factor-secret">"#)
        .expect("settings contain the authenticator enrollment secret")
        .1
        .split('<')
        .next()
        .unwrap()
        .split_whitespace()
        .collect::<String>();
    let secret = BASE32_NOPAD.decode(secret.as_bytes()).unwrap();
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &secret);
    let counter = (Utc::now().timestamp() / 30).to_be_bytes();
    let tag = hmac::sign(&key, &counter);
    let bytes = tag.as_ref();
    let offset = usize::from(bytes[19] & 15);
    let pin = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) & 0x7fff_ffff;
    let (status, recovery) = post(
        &base,
        PROFILE,
        &owner,
        &[
            ("authenticity_token", csrf(&page)),
            ("current_password", PASSWORD),
            ("pin_code", &format!("{:06}", pin % 1_000_000)),
        ],
    );
    assert_eq!(status, 200);
    let payload = recovery
        .split_once(r#"class="js-2fa-recovery-codes" data-codes=""#)
        .expect("enrollment returns recovery codes")
        .1
        .split('"')
        .next()
        .unwrap()
        .replace("&quot;", "\"");
    let codes: Vec<String> = serde_json::from_str(&payload).unwrap();
    let code = codes.first().expect("at least one recovery code").as_str();
    assert_eq!(read_identity(&base, &owner), 200);

    let (left, status, left_challenge) = start(&base, root.path(), "first-challenge");
    assert_eq!(status, 200);
    assert!(left_challenge.contains(r#"id="js-2fa" data-path="/users/sign_in""#));
    let (right, status, right_challenge) = start(&base, root.path(), "second-challenge");
    assert_eq!(status, 200);
    assert!(right_challenge.contains(r#"id="js-2fa" data-path="/users/sign_in""#));
    assert_eq!(read_identity(&base, &left), 401);
    assert_eq!(read_identity(&base, &right), 401);

    let gate = Barrier::new(3);
    let redeem = |jar: &str, challenge: &str| {
        gate.wait();
        post(
            &base,
            LOGIN,
            jar,
            &[
                ("authenticity_token", csrf(challenge)),
                ("user[otp_attempt]", code),
                ("two_factor_method", "recovery"),
            ],
        )
        .0
    };
    let mut outcomes = thread::scope(|scope| {
        let first = scope.spawn(|| [redeem(&left, &left_challenge), read_identity(&base, &left)]);
        let second = scope.spawn(|| {
            [
                redeem(&right, &right_challenge),
                read_identity(&base, &right),
            ]
        });
        gate.wait();
        [first.join().unwrap(), second.join().unwrap()]
    });
    outcomes.sort_unstable();
    assert_eq!(outcomes, [[302, 200], [401, 401]]);
}
