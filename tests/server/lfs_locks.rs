// Ported from tests/lfs_locks.py: native git-lfs lock/locks/unlock clients over
// SSH and HTTP, owner force-unlock, lock paging, the read ACL, concurrent
// acquisition collisions, and the server-side Git push / merge-request checks.
use crate::transport::git_ssh::{SshKey, listen_info};
use crate::{Api, GitAccount, Postgres, checked, request_bytes, serve_with_args};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::thread;

fn create_user(postgres: &Postgres, name: &str) -> String {
    String::from_utf8(checked(postgres.forge().args(["create-user", name])))
        .unwrap()
        .trim()
        .to_owned()
}

// The driver's git environment: the fixture gitconfig carries the credential
// helper, and the identity env keeps every commit attributable to the test.
fn git_command(work: &Path, root: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(work)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("gitconfig"))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Binary")
        .env("GIT_AUTHOR_EMAIL", "large@example.invalid")
        .env("GIT_COMMITTER_NAME", "Binary")
        .env("GIT_COMMITTER_EMAIL", "large@example.invalid");
    command
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git, git-lfs, curl and OpenSSH"]
fn lfs_locks_ssh_and_http_clients_enforce_pushes_and_merges() {
    let temp = tempfile::Builder::new()
        .prefix("forge-lfs-locks-")
        .tempdir()
        .unwrap();
    let root = temp.path();
    let postgres = Postgres::start(root);
    let (app, base) = serve_with_args(postgres.forge(), root, &["--ssh-listen", "127.0.0.1:0"]);
    let owner_token = create_user(&postgres, "alice");
    let guest_token = create_user(&postgres, "guest");
    let outside_token = create_user(&postgres, "outside");
    let owner = GitAccount::with_token(root, &base, "alice", &owner_token);
    let guest = GitAccount::with_token(root, &base, "guest", &guest_token);
    let outside = GitAccount::with_token(root, &base, "outside", &outside_token);
    let owner_api = Api::new(&base, &owner);
    owner_api.expect("POST", "/api/projects", Some(json!({"name": "locks"})), 201);
    let member = "/api/projects/alice/locks/members/guest";
    owner_api.expect("PUT", member, Some(json!({"role": "writer"})), 204);
    let remote = format!("{base}/alice/locks.git");
    let (port, known_hosts) = listen_info(root);
    let ssh = format!("ssh://git@127.0.0.1:{port}/alice/locks.git");
    let owner_key = SshKey::register(root, "alice", owner_api);
    let guest_key = SshKey::register(root, "guest", Api::new(&base, &guest));
    let locks = "/alice/locks.git/info/lfs/locks";
    let post = |path: &str, auth: &str, data: &str| -> (u16, Vec<u8>) {
        request_bytes(
            &base,
            path,
            &[
                "--request",
                "POST",
                "--header",
                auth,
                "--header",
                "Accept: application/vnd.git-lfs+json",
                "--header",
                "Content-Type: application/vnd.git-lfs+json",
                "--data",
                data,
            ],
        )
    };
    let get = |path: &str, auth: &str| -> (u16, Vec<u8>) {
        request_bytes(
            &base,
            path,
            &[
                "--header",
                auth,
                "--header",
                "Accept: application/vnd.git-lfs+json",
            ],
        )
    };
    // The credential fixture lets every HTTP git command authenticate as its user.
    let helper = root.join("git-credential-fixture");
    fs::write(
        &helper,
        "#!/bin/sh\nif [ \"$1\" = get ]; then printf \"username=%s\\npassword=%s\\n\" \"$FORGE_FIXTURE_USER\" \"$FORGE_FIXTURE_TOKEN\"; fi\n",
    )
    .unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    checked(
        Command::new("git")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", root.join("gitconfig"))
            .args([
                "config",
                "--global",
                "credential.helper",
                helper.to_str().unwrap(),
            ]),
    );
    let work = root.join("lock-work");
    fs::create_dir(&work).unwrap();
    let git = |args: &[&str]| -> Vec<u8> {
        let mut command = git_command(&work, root);
        command.args(args);
        checked(&mut command)
    };
    let http = |name: &str, token: &str| -> Command {
        let mut command = git_command(&work, root);
        command
            .env("FORGE_FIXTURE_USER", name)
            .env("FORGE_FIXTURE_TOKEN", token);
        command
    };
    git(&["init", "-b", "main"]);
    git(&["lfs", "install", "--local"]);
    let path = "art/Модель 01.txt";
    fs::create_dir_all(work.join("art")).unwrap();
    fs::write(work.join(path), "base\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "Base"]);
    git(&["remote", "add", "origin", &remote]);
    git(&["remote", "add", "ssh-origin", &ssh]);
    let mut command = http("alice", &owner_token);
    command.args(["push", "origin", "main", "HEAD:refs/heads/review-base"]);
    checked(&mut command);
    let first = String::from_utf8(git(&["rev-parse", "HEAD"]))
        .unwrap()
        .trim()
        .to_owned();
    fs::write(work.join(path), "incoming\n").unwrap();
    git(&["commit", "-am", "Proposed change"]);
    let mut command = http("alice", &owner_token);
    command.args(["push", "origin", "HEAD:refs/heads/review-work"]);
    checked(&mut command);
    let mr = "/api/v4/projects/alice%2Flocks/merge_requests";
    let created: Value = serde_json::from_str(
        &owner_api.expect(
            "POST",
            mr,
            Some(json!({"title": "Change a locked file", "source_branch": "review-work", "target_branch": "review-base"})),
            201,
        ),
    )
    .unwrap();
    let merge = format!("{mr}/{}/merge", created["iid"].as_i64().unwrap());
    let mut command = guest_key.git(&guest, &work, &known_hosts);
    command.args(["lfs", "lock", "--json", "--remote=ssh-origin", path]);
    let locked: Vec<Value> = serde_json::from_slice(&checked(&mut command)).unwrap();
    assert_eq!(locked.len(), 1);
    assert_eq!(locked[0]["path"], json!(path));
    assert_eq!(locked[0]["owner"]["name"], json!("guest"));
    let lock_id = locked[0]["id"].as_str().unwrap().to_owned();
    let (status, _) = get(locks, &outside.basic);
    assert_eq!(status, 404);
    let (status, body) = post(locks, &owner.basic, &json!({"path": path}).to_string());
    assert_eq!(status, 409, "{:?}", String::from_utf8_lossy(&body));
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["lock"]["id"], json!(lock_id));
    let (status, body) = post(&format!("{locks}/verify"), &guest.basic, "{}");
    assert_eq!(status, 200);
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["ours"][0]["id"], json!(lock_id));
    let (status, body) = post(&format!("{locks}/verify"), &owner.basic, "{}");
    assert_eq!(status, 200);
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["theirs"][0]["id"], json!(lock_id));
    let mut command = http("alice", &owner_token);
    command.args(["lfs", "locks", "--json", &format!("--path={path}")]);
    let listed: Vec<Value> = serde_json::from_slice(&checked(&mut command)).unwrap();
    assert_eq!(listed[0]["id"], json!(lock_id));
    owner_api.expect("PUT", &merge, Some(json!({})), 409);
    let (status, _) = post(&format!("{locks}/{lock_id}/unlock"), &owner.basic, "{}");
    assert_eq!(status, 403);
    // Ordinary ref operations still check locks when the client has no pre-push hook.
    let mut denied = http("alice", &owner_token);
    denied.args([
        "-c",
        "core.hooksPath=/dev/null",
        "push",
        "origin",
        "HEAD:main",
    ]);
    let output = denied.output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("locked in Git LFS"), "{stderr}");
    let mut command = http("alice", &owner_token);
    command.args(["ls-remote", "origin", "refs/heads/main"]);
    let heads = String::from_utf8(checked(&mut command)).unwrap();
    assert_eq!(heads.split_whitespace().next(), Some(first.as_str()));
    let mut denied = owner_key.git(&owner, &work, &known_hosts);
    denied.args([
        "-c",
        "core.hooksPath=/dev/null",
        "push",
        "ssh-origin",
        "HEAD:main",
    ]);
    let output = denied.output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("locked in Git LFS"), "{stderr}");
    let mut command = owner_key.git(&owner, &work, &known_hosts);
    command.args(["ls-remote", "ssh-origin", "refs/heads/main"]);
    let heads = String::from_utf8(checked(&mut command)).unwrap();
    assert_eq!(heads.split_whitespace().next(), Some(first.as_str()));
    // A new branch introducing a change and then reverting it has no net diff.
    git(&["checkout", "-B", "round-trip", &first]);
    fs::write(work.join(path), "temporary\n").unwrap();
    git(&["commit", "-am", "Temporary edit"]);
    fs::write(work.join(path), "base\n").unwrap();
    git(&["commit", "-am", "Revert edit"]);
    let mut denied = http("alice", &owner_token);
    denied.args([
        "-c",
        "core.hooksPath=/dev/null",
        "push",
        "origin",
        "round-trip",
    ]);
    let output = denied.output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("locked in Git LFS"), "{stderr}");
    git(&["checkout", "-B", "unrelated", &first]);
    fs::write(work.join("other.txt"), "unrelated\n").unwrap();
    git(&["add", "other.txt"]);
    git(&["commit", "-m", "Independent file"]);
    let mut command = http("alice", &owner_token);
    command.args(["push", "origin", "unrelated"]);
    checked(&mut command);
    let mut command = guest_key.git(&guest, &work, &known_hosts);
    command.args(["lfs", "unlock", "--remote=ssh-origin", "--id", &lock_id]);
    checked(&mut command);
    owner_api.expect("PUT", &merge, Some(json!({})), 200);
    // Four simultaneous acquisitions of one path produce a single owner.
    let (tx, rx) = mpsc::channel();
    let mut handles = Vec::new();
    for _ in 0..4 {
        let tx = tx.clone();
        let base = base.clone();
        let auth = owner.basic.clone();
        handles.push(thread::spawn(move || {
            let (status, _) = request_bytes(
                &base,
                locks,
                &[
                    "--request",
                    "POST",
                    "--header",
                    &auth,
                    "--header",
                    "Content-Type: application/vnd.git-lfs+json",
                    "--data",
                    r#"{"path":"shared.dat"}"#,
                ],
            );
            tx.send(status).unwrap()
        }));
    }
    drop(tx);
    for handle in handles {
        handle.join().unwrap();
    }
    let mut codes: Vec<u16> = Vec::new();
    while let Ok(code) = rx.recv() {
        codes.push(code);
    }
    codes.sort_unstable();
    assert_eq!(codes, vec![201, 409, 409, 409]);
    let (status, body) = get(&format!("{locks}?path=shared.dat"), &owner.basic);
    assert_eq!(status, 200);
    let held = serde_json::from_slice::<Value>(&body).unwrap()["locks"][0].clone();
    let (status, _) = post(
        &format!("{locks}/{}/unlock", held["id"].as_str().unwrap()),
        &guest.basic,
        r#"{"force":true}"#,
    );
    assert_eq!(status, 403);
    let (status, body) = post(locks, &guest.basic, r#"{"path":"second.dat"}"#);
    assert_eq!(status, 201);
    let owned = serde_json::from_slice::<Value>(&body).unwrap()["lock"].clone();
    let (status, body) = get(&format!("{locks}?limit=1"), &owner.basic);
    assert_eq!(status, 200);
    let first_page: Value = serde_json::from_slice(&body).unwrap();
    let (status, body) = get(
        &format!(
            "{locks}?limit=1&cursor={}",
            first_page["next_cursor"].as_str().unwrap()
        ),
        &owner.basic,
    );
    assert_eq!(status, 200);
    let second: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(first_page["locks"][0]["id"], held["id"]);
    assert_eq!(second["locks"][0]["id"], owned["id"]);
    let (status, _) = post(
        &format!("{locks}/{}/unlock", owned["id"].as_str().unwrap()),
        &owner.basic,
        r#"{"force":true}"#,
    );
    assert_eq!(status, 200);
    owner_api.expect("PUT", member, Some(json!({"role": "reader"})), 204);
    let (status, _) = get(locks, &guest.basic);
    assert_eq!(status, 200);
    let (status, _) = post(locks, &guest.basic, r#"{"path":"denied"}"#);
    assert_eq!(status, 403);
    drop(app);
}
