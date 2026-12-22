use super::{Postgres, header_value, request, request_with_headers, serve};

const ORIGIN: &str = "http://localhost";
const ENTRIES: [&str; 2] = ["pages.sessions.new.", "pages.registrations.new."];

fn scripts(page: &str) -> Vec<&str> {
    page.split(r#"<script defer src=""#)
        .skip(1)
        .map(|script| script.split_once('"').unwrap().0)
        .collect()
}

#[test]
#[ignore = "requires local PostgreSQL executables and curl"]
fn every_signed_out_form_loads_the_language_switcher() {
    let root = tempfile::Builder::new()
        .prefix("forge-login-language-")
        .tempdir()
        .unwrap();
    let postgres = Postgres::start(root.path());
    let mut command = postgres.forge();
    // Passkeys need HTTPS or localhost.
    command.env("FORGE_PUBLIC_URL", ORIGIN);
    let (_app, base) = serve(command, root.path());

    let (_, sign_in) = request(&base, "/users/sign_in", &[]);
    let switcher = scripts(&sign_in)
        .into_iter()
        .find(|path| {
            request(&base, path, &[])
                .1
                .contains(r#"querySelector(".js-language-switcher")"#)
        })
        .expect("a sign-in script mounts the language switcher");

    let token = "a".repeat(64);
    let reset_link = format!("/users/password/edit?reset_password_token={token}");
    let reset_token = format!("user[reset_password_token]={token}");
    // An unknown token is rejected, and that answer is the request form again.
    let forms: [(&str, &str, &[&str], u16); 9] = [
        ("/users/sign_in", "sessions:new", &[], 200),
        ("/users/sign_up", "registrations:new", &[], 200),
        ("/users/password/new", "passwords:new", &[], 200),
        (
            "/users/password",
            "passwords:new",
            &["user[email]=missing@example.test"],
            200,
        ),
        (
            "/users/password",
            "passwords:new",
            &["_method=put", &reset_token],
            422,
        ),
        (&reset_link, "passwords:edit", &[], 200),
        ("/users/password/edit", "passwords:new", &[], 422),
        ("/users/unlock/new", "devise:unlocks:new", &[], 200),
        (
            "/users/passkeys/sign_in",
            "sessions:passkeys",
            &["remember_me=0"],
            200,
        ),
    ];
    let origin = format!("Origin: {ORIGIN}");
    let headers_file = root.path().join("headers");
    for (path, id, fields, expected) in forms {
        for language in ["en", "ru"] {
            let cookie = format!("preferred_language={language}");
            let mut options = vec!["--cookie", &cookie, "--header", &origin];
            options.extend(fields.iter().flat_map(|field| ["--data-urlencode", field]));
            let (status, headers, page) =
                request_with_headers(&base, path, &options, &headers_file);
            let context = format!("{path} {id} {language}");
            assert_eq!(status, expected, "{context}");
            assert!(page.contains(&format!(r#"data-page="{id}""#)), "{context}");
            let locale = format!(r#"data-gitlab-ui-locale="{language}""#);
            assert!(page.contains(&locale), "{context}");
            assert_eq!(page.matches(r#"class="js-language-switcher""#).count(), 1);
            for locale in ["en", "ru"] {
                assert!(
                    page.contains(&format!(r#"{{"value":"{locale}","#)),
                    "{context}"
                );
            }

            let scripts = scripts(&page);
            assert!(scripts.contains(&switcher), "{context} misses {switcher}");
            let mounts = |script: &&&str| ENTRIES.iter().any(|entry| script.contains(entry));
            assert_eq!(scripts.iter().filter(mounts).count(), 1, "{context}");

            assert_eq!(header_value(&headers, "cache-control"), Some("no-store"));
            assert_eq!(page.contains(&token), path == reset_link, "{context}");
            if path == reset_link {
                assert_eq!(
                    header_value(&headers, "referrer-policy"),
                    Some("strict-origin")
                );
                assert!(!headers.contains(&token));
            }
        }
    }
}
