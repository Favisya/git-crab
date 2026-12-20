use super::{GitAccount, Postgres, checked, request, serve, wait_for};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn head(account: &GitAccount, dir: &Path, url: &str) -> String {
    String::from_utf8(checked(account.git(dir).args([
        "ls-remote",
        url,
        "refs/heads/main",
    ])))
    .unwrap()
    .split_whitespace()
    .next()
    .expect("the wiki branch has a head")
    .to_owned()
}

// Verify wiki history, durable Git publication and a clean PostgreSQL and
// repository restore: a stale checkout cannot fold into an earlier tip, a
// corrupted main is repaired from the committed database tip on the next Git
// read, archive freezes pushes, and the restored cluster serves three versions
// under a stable page ID after an fsck-verified backup.
#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn wiki_recovery_preserves_history_and_restores_cleanly() {
    let root = tempfile::Builder::new()
        .prefix("forge-wiki-recovery-")
        .tempdir()
        .unwrap();
    let root = root.path();
    let live = root.join("live");
    let restored = root.join("restored");
    let snapshot = root.join("backup");
    fs::create_dir(&live).unwrap();
    fs::create_dir(&restored).unwrap();
    let token;
    let visitor_token;
    let project_id;
    let meta_id;
    let initial;
    let final_sha;
    let durable;
    {
        let live_pg = Postgres::start(&live);
        token = String::from_utf8(checked(live_pg.forge().args(["create-user", "owner"])))
            .unwrap()
            .trim()
            .to_owned();
        visitor_token =
            String::from_utf8(checked(live_pg.forge().args(["create-user", "visitor"])))
                .unwrap()
                .trim()
                .to_owned();
        let (app, base) = serve(live_pg.forge(), &live);
        let owner = GitAccount::with_token(&live, &base, "owner", &token);
        let outsider = GitAccount::with_token(&live, &base, "visitor", &visitor_token);
        let (status, body) = request(
            &base,
            "/api/v4/projects",
            &[
                "--header",
                &owner.private,
                "--json",
                r#"{"name":"handbook","visibility":"private","initialize_with_readme":true}"#,
            ],
        );
        assert_eq!(status, 201, "{body}");
        let project: Value = serde_json::from_str(&body).unwrap();
        project_id = project["id"].as_i64().unwrap();
        let scope = format!("/api/v4/projects/{project_id}");
        let wiki = format!("{scope}/wikis");
        let url = format!("{base}/owner/handbook.wiki.git");
        let (status, body) = request(
            &base,
            &wiki,
            &[
                "--header",
                &owner.private,
                "--json",
                r#"{"title":"home","content":"original\n"}"#,
            ],
        );
        assert_eq!(status, 201, "{body}");
        let page: Value = serde_json::from_str(&body).unwrap();
        meta_id = page["wiki_page_meta_id"].clone();
        initial = head(&owner, &live, &url);
        let checkout = live.join("client");
        checked(
            owner
                .git(&live)
                .args(["clone", &url, checkout.to_str().unwrap()]),
        );
        checked(
            owner
                .git(&checkout)
                .args(["config", "user.name", "Handbook editor"]),
        );
        checked(
            owner
                .git(&checkout)
                .args(["config", "user.email", "editor@example.invalid"]),
        );
        fs::write(checkout.join("home.md"), b"updated\n").unwrap();
        checked(owner.git(&checkout).args(["commit", "-am", "Publish wiki"]));
        checked(owner.git(&checkout).args(["push", "origin", "HEAD:main"]));
        final_sha = head(&owner, &live, &url);
        assert_ne!(final_sha, initial);
        let (status, body) = request(
            &base,
            &format!("{wiki}/home"),
            &["--header", &owner.private],
        );
        assert_eq!(status, 200, "{body}");
        let shown: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(shown["wiki_page_meta_id"], meta_id);
        let (status, body) = request(
            &base,
            &format!("{wiki}/home?version={initial}"),
            &["--header", &owner.private],
        );
        assert_eq!(status, 200, "{body}");
        let versioned: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(versioned["content"], json!("original\n"));
        // An outsider sees neither the wiki API nor the wiki Git repository.
        let denied = outsider
            .git(&live)
            .args(["ls-remote", &url])
            .output()
            .unwrap();
        assert!(!denied.status.success());
        assert_eq!(
            request(&base, &wiki, &["--header", &outsider.private]).0,
            404
        );
        // A later edit cannot be folded silently into an earlier Git checkout.
        let (status, body) = request(
            &base,
            &format!("{wiki}/home"),
            &[
                "--header",
                &owner.private,
                "--request",
                "PUT",
                "--json",
                r#"{"content":"current head\n"}"#,
            ],
        );
        assert_eq!(status, 200, "{body}");
        durable = head(&owner, &live, &url);
        fs::write(checkout.join("home.md"), b"competing change\n").unwrap();
        checked(
            owner
                .git(&checkout)
                .args(["commit", "-am", "Stale checkout"]),
        );
        let stale = owner
            .git(&checkout)
            .args(["push", "origin", "HEAD:main"])
            .output()
            .unwrap();
        assert!(!stale.status.success());
        assert_eq!(head(&owner, &live, &url), durable);
        // A rewritten main is repaired from the committed database tip on the
        // next Git read, and the prepared ref disappears with it.
        let canonical = fs::read_dir(live.join("repos"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find_map(|path| {
                let wiki = path.join("forge-wiki.git");
                wiki.is_dir().then_some(wiki)
            })
            .expect("the canonical wiki repository");
        let local = |args: &[&str]| -> Vec<u8> {
            let mut command = Command::new("git");
            command
                .arg("--git-dir")
                .arg(canonical.to_str().unwrap())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_TERMINAL_PROMPT", "0")
                .args(args);
            checked(&mut command)
        };
        local(&["update-ref", "refs/forge/wiki-prepared", &durable]);
        local(&["update-ref", "refs/heads/main", &final_sha, &durable]);
        assert_eq!(head(&owner, &live, &url), durable);
        assert!(local(&["for-each-ref", "refs/forge/wiki-prepared"]).is_empty());
        // Archive freezes pushes while the published tip stays durable.
        assert_eq!(
            request(
                &base,
                &format!("{scope}/archive"),
                &["--header", &owner.private, "--request", "POST"]
            )
            .0,
            201
        );
        checked(owner.git(&checkout).args(["fetch", "origin"]));
        checked(
            owner
                .git(&checkout)
                .args(["reset", "--hard", "origin/main"]),
        );
        fs::write(checkout.join("archive.md"), b"archived project").unwrap();
        checked(owner.git(&checkout).args(["add", "archive.md"]));
        checked(
            owner
                .git(&checkout)
                .args(["commit", "-m", "Archived project change"]),
        );
        let frozen = owner
            .git(&checkout)
            .args(["push", "origin", "HEAD:main"])
            .output()
            .unwrap();
        assert!(!frozen.status.success());
        assert_eq!(head(&owner, &live, &url), durable);
        assert_eq!(
            request(
                &base,
                &format!("{scope}/unarchive"),
                &["--header", &owner.private, "--request", "POST"]
            )
            .0,
            201
        );
        assert_eq!(
            request(
                &base,
                &format!("{scope}/repository_size"),
                &["--header", &owner.private, "--request", "POST"]
            )
            .0,
            201
        );
        let stats = wait_for(15, "the wiki size to be measured", || {
            let (status, body) = request(
                &base,
                &format!("{scope}?statistics=true"),
                &["--header", &owner.private],
            );
            assert_eq!(status, 200, "{body}");
            let stats = serde_json::from_str::<Value>(&body).unwrap()["statistics"].clone();
            (stats["wiki_size"].as_i64().unwrap_or_default() > 0).then_some(stats)
        });
        assert!(
            stats["storage_size"].as_i64().unwrap()
                >= stats["repository_size"].as_i64().unwrap()
                    + stats["wiki_size"].as_i64().unwrap()
        );
        drop(app);
        checked(live_pg.forge().args([
            "backup",
            "--repos",
            live.join("repos").to_str().unwrap(),
            "--destination",
            snapshot.to_str().unwrap(),
        ]));
        let verified: Value = serde_json::from_str(
            &String::from_utf8(checked(live_pg.forge().args([
                "verify-backup",
                "--source",
                snapshot.to_str().unwrap(),
                "--git-fsck",
            ])))
            .unwrap(),
        )
        .unwrap();
        assert!(verified["git_fsck"].as_bool().unwrap());
    }
    let restored_pg = Postgres::start(&restored);
    checked(restored_pg.forge().args([
        "restore",
        "--source",
        snapshot.to_str().unwrap(),
        "--repos",
        restored.join("repos").to_str().unwrap(),
    ]));
    let (_app, base) = serve(restored_pg.forge(), &restored);
    let owner = GitAccount::with_token(&restored, &base, "owner", &token);
    let url = format!("{base}/owner/handbook.wiki.git");
    assert_eq!(head(&owner, &restored, &url), durable);
    let wiki = format!("/api/v4/projects/{project_id}/wikis");
    let (status, body) = request(
        &base,
        &format!("{wiki}/home"),
        &["--header", &owner.private],
    );
    assert_eq!(status, 200, "{body}");
    let page: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(page["wiki_page_meta_id"], meta_id);
    assert_eq!(page["content"], json!("current head\n"));
    let (status, body) = request(
        &base,
        &format!("{wiki}/home?version={final_sha}"),
        &["--header", &owner.private],
    );
    assert_eq!(status, 200, "{body}");
    let updated: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(updated["content"], json!("updated\n"));
    let (status, body) = request(
        &base,
        &format!("{wiki}/home?version={initial}"),
        &["--header", &owner.private],
    );
    assert_eq!(status, 200, "{body}");
    let original: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(original["content"], json!("original\n"));
    let visitor = GitAccount::with_token(&restored, &base, "visitor", &visitor_token);
    assert_eq!(
        request(&base, &wiki, &["--header", &visitor.private]).0,
        404
    );
}
