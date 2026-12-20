// Ported from tests/lfs.py: the whole Git LFS Basic Transfer exercise — push,
// fresh clone, SHA-256 and fsck, ranged downloads, project ACL, concurrent
// uploads, an interrupted upload reclaimed by the restart, and the restored
// checkout with its lock and audit. The driver called lfs_locks.check() only
// for its return value; the inline lock below covers the same persistence
// guarantee, and tests/server/lfs_locks.rs owns the full lock scenario.
use crate::transport::git_ssh::{SshKey, listen_info};
use crate::{
    Api, GitAccount, Postgres, checked, header_value, request_bytes, serve_with_args, wait_for,
};
use rand::Rng;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::net::TcpStream;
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

fn sha256_hex(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

// The driver's git environment: the fixture gitconfig carries the global LFS
// filters and the credential helper, and the identity env keeps commits
// attributable to the test.
fn git_env(cwd: &Path, root: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(cwd)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("gitconfig"))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Binary")
        .env("GIT_AUTHOR_EMAIL", "large@example.invalid")
        .env("GIT_COMMITTER_NAME", "Binary")
        .env("GIT_COMMITTER_EMAIL", "large@example.invalid");
    command
}

fn batch(base: &str, name: &str, auth: &str, operation: &str, object: &Value) -> (u16, Vec<u8>) {
    request_bytes(
        base,
        &format!("/alice/{name}.git/info/lfs/objects/batch"),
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
            &json!({"operation": operation, "objects": [object.clone()]}).to_string(),
        ],
    )
}

fn post_json(base: &str, path: &str, auth: &str, payload: &Value) -> (u16, Vec<u8>) {
    request_bytes(
        base,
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
            &payload.to_string(),
        ],
    )
}

// The driver's request(): status, headers and the raw body, which for LFS
// content is not valid UTF-8, so the body never goes through a String.
fn fetch(base: &str, path: &str, options: &[&str], headers_file: &Path) -> (u16, Vec<u8>, String) {
    let mut curl = Command::new("curl");
    curl.args([
        "--silent",
        "--show-error",
        "--noproxy",
        "*",
        "--max-time",
        "5",
        "--write-out",
        "\n%{http_code}",
        "--dump-header",
    ])
    .arg(headers_file)
    .args(options)
    .arg(format!("{base}{path}"));
    let mut body = checked(&mut curl);
    let separator = body
        .iter()
        .rposition(|byte| *byte == b'\n')
        .expect("curl wrote no status line");
    let status = str::from_utf8(&body[separator + 1..])
        .unwrap()
        .parse()
        .unwrap();
    body.truncate(separator);
    (status, body, fs::read_to_string(headers_file).unwrap())
}

fn staged(stage: &Path) -> bool {
    fs::read_dir(stage)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .any(|entry| entry.file_name().to_string_lossy().starts_with("upload-"))
        })
        .unwrap_or(false)
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git, git-lfs, curl and OpenSSH"]
fn lfs_push_clone_range_acl_and_restored_checkout() {
    let temp = tempfile::Builder::new()
        .prefix("forge-lfs-")
        .tempdir()
        .unwrap();
    let root = temp.path();
    let root_db = root.join("live");
    fs::create_dir(&root_db).unwrap();
    let postgres = Postgres::start(&root_db);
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
    let mut install = Command::new("git");
    install
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("gitconfig"));
    install.args(["lfs", "install", "--skip-repo"]);
    checked(&mut install);
    let mut contents = vec![0u8; 2 * 1024 * 1024 + 19];
    rand::rng().fill_bytes(&mut contents);
    let oid = sha256_hex(&contents);
    let (mut app, base) =
        serve_with_args(postgres.forge(), &root_db, &["--ssh-listen", "127.0.0.1:0"]);
    let owner_token = create_user(&postgres, "alice");
    let guest_token = create_user(&postgres, "guest");
    let outside_token = create_user(&postgres, "outside");
    let owner = GitAccount::with_token(root, &base, "alice", &owner_token);
    let guest = GitAccount::with_token(root, &base, "guest", &guest_token);
    let outside = GitAccount::with_token(root, &base, "outside", &outside_token);
    let owner_api = Api::new(&base, &owner);
    let guest_api = Api::new(&base, &guest);
    for name in ["content", "other"] {
        owner_api.expect("POST", "/api/projects", Some(json!({"name": name})), 201);
    }
    let member = "/api/projects/alice/content/members/guest";
    owner_api.expect("PUT", member, Some(json!({"role": "reader"})), 204);
    let git_at = |cwd: &Path, args: &[&str]| -> Vec<u8> {
        let mut command = git_env(cwd, root);
        command.args(args);
        checked(&mut command)
    };
    let http = |cwd: &Path, name: &str, token: &str| -> Command {
        let mut command = git_env(cwd, root);
        command
            .env("FORGE_FIXTURE_USER", name)
            .env("FORGE_FIXTURE_TOKEN", token);
        command
    };
    // The publish repository tracks *.bin, so the commit stores a pointer.
    let before = root.join("publish");
    fs::create_dir(&before).unwrap();
    git_at(&before, &["init", "-b", "main"]);
    git_at(&before, &["lfs", "install", "--local"]);
    git_at(&before, &["lfs", "track", "*.bin"]);
    fs::write(before.join("asset.bin"), &contents).unwrap();
    git_at(&before, &["add", "."]);
    git_at(&before, &["commit", "-m", "Publish LFS file"]);
    let pointer = String::from_utf8(git_at(&before, &["show", "HEAD:asset.bin"])).unwrap();
    assert!(pointer.contains(&oid));
    assert!(pointer.len() < 180);
    let remote = format!("{base}/alice/content.git");
    git_at(&before, &["remote", "add", "origin", &remote]);
    let mut command = http(&before, "alice", &owner_token);
    command.args(["push", "origin", "main"]);
    checked(&mut command);
    let clone = root.join("clone");
    let mut command = http(root, "guest", &guest_token);
    command.args(["clone", &remote, clone.to_str().unwrap()]);
    checked(&mut command);
    assert_eq!(fs::read(clone.join("asset.bin")).unwrap(), contents);
    let mut command = http(&clone, "guest", &guest_token);
    command.args(["lfs", "fsck"]);
    checked(&mut command);
    let obj = json!({"oid": oid, "size": contents.len()});
    // The SSH identity authenticates LFS operations and moves content itself.
    let (port, known_hosts) = listen_info(&root_db);
    let ssh_remote = format!("ssh://git@127.0.0.1:{port}/alice/content.git");
    let owner_key = SshKey::register(&root_db, "alice", owner_api);
    let guest_key = SshKey::register(&root_db, "guest", guest_api);
    let authenticate = |key: &SshKey, mode: &str| -> std::process::Output {
        let mut probe = key.ssh(&known_hosts);
        probe.args([
            "-p",
            &port,
            "git@127.0.0.1",
            "git-lfs-authenticate",
            "alice/content.git",
            mode,
        ]);
        probe.output().unwrap()
    };
    let denied = authenticate(&guest_key, "upload");
    assert!(!denied.status.success());
    let granted = authenticate(&guest_key, "download");
    assert!(
        granted.status.success(),
        "{}",
        String::from_utf8_lossy(&granted.stderr)
    );
    let grant: Value = serde_json::from_slice(&granted.stdout).unwrap();
    assert_eq!(
        grant["href"],
        json!(format!("{base}/alice/content.git/info/lfs"))
    );
    assert!(grant["expires_in"].as_u64().unwrap() > 0);
    let ticket = format!(
        "Authorization: {}",
        grant["header"]["Authorization"].as_str().unwrap()
    );
    let (status, _) = batch(&base, "content", &ticket, "download", &obj);
    assert_eq!(status, 200);
    let (status, _) = batch(&base, "content", &ticket, "upload", &obj);
    assert_eq!(status, 403);
    let own_grant = authenticate(&owner_key, "download");
    assert!(own_grant.status.success());
    let own_ticket = format!(
        "Authorization: {}",
        serde_json::from_slice::<Value>(&own_grant.stdout).unwrap()["header"]["Authorization"]
            .as_str()
            .unwrap()
    );
    let (status, _) = batch(&base, "other", &own_ticket, "download", &obj);
    assert_eq!(status, 404);
    let ssh_git = |key: &SshKey, account: &GitAccount, cwd: &Path| -> Command {
        let mut command = key.git(account, cwd, &known_hosts);
        // The cloned checkout smudges through the globally installed LFS filters.
        command.env("GIT_CONFIG_GLOBAL", root.join("gitconfig"));
        command
    };
    let copy = root.join("ssh-reader");
    let mut command = ssh_git(&guest_key, &guest, &root_db);
    command.args(["clone", &ssh_remote, copy.to_str().unwrap()]);
    checked(&mut command);
    assert_eq!(fs::read(copy.join("asset.bin")).unwrap(), contents);
    let mut second = vec![0u8; 129_000];
    rand::rng().fill_bytes(&mut second);
    fs::write(before.join("ssh.bin"), &second).unwrap();
    git_at(&before, &["add", "ssh.bin"]);
    git_at(&before, &["commit", "-m", "Transfer using SSH identity"]);
    git_at(&before, &["remote", "add", "key-origin", &ssh_remote]);
    let mut command = ssh_git(&owner_key, &owner, &before);
    command.args(["push", "key-origin", "HEAD:refs/heads/ssh-lfs"]);
    checked(&mut command);
    let mut command = ssh_git(&guest_key, &guest, &copy);
    command.args(["fetch", "origin", "ssh-lfs"]);
    checked(&mut command);
    let mut command = ssh_git(&guest_key, &guest, &copy);
    command.args(["checkout", "--detach", "FETCH_HEAD"]);
    checked(&mut command);
    assert_eq!(fs::read(copy.join("ssh.bin")).unwrap(), second);
    // One lock must survive the backup/restore round trip below.
    owner_api.expect("POST", "/api/projects", Some(json!({"name": "locks"})), 201);
    let (status, body) = post_json(
        &base,
        "/alice/locks.git/info/lfs/locks",
        &owner.basic,
        &json!({"path": "persistent.dat"}),
    );
    assert_eq!(status, 201);
    let saved_lock = serde_json::from_slice::<Value>(&body).unwrap()["lock"].clone();
    guest_api.expect(
        "DELETE",
        &format!("/api/ssh-keys/{}", guest_key.id()),
        None,
        204,
    );
    let (status, _) = batch(&base, "content", &ticket, "download", &obj);
    assert_eq!(status, 401);
    // The batch ACLs: the stored object is readable but not re-uploadable.
    let (status, _) = batch(&base, "content", &outside.basic, "download", &obj);
    assert_eq!(status, 404);
    let (status, _) = batch(&base, "content", &guest.basic, "upload", &obj);
    assert_eq!(status, 403);
    let (status, body) = batch(&base, "content", &owner.basic, "upload", &obj);
    assert_eq!(status, 200);
    let row = serde_json::from_slice::<Value>(&body).unwrap()["objects"][0].clone();
    assert!(row.get("actions").is_none());
    let (status, body) = batch(&base, "other", &owner.basic, "download", &obj);
    assert_eq!(status, 200);
    let row = serde_json::from_slice::<Value>(&body).unwrap()["objects"][0].clone();
    assert_eq!(row["error"]["code"], json!(404));
    let (status, body) = batch(&base, "content", &guest.basic, "download", &obj);
    assert_eq!(status, 200);
    let download = serde_json::from_slice::<Value>(&body).unwrap()["objects"][0]["actions"]
        ["download"]["href"]
        .as_str()
        .unwrap()
        .to_owned();
    let download_path = download.strip_prefix(&base).unwrap().to_owned();
    let headers_file = root.join("range-headers.txt");
    // Ranged downloads slice the stored object exactly.
    let (status, part, headers) = fetch(
        &base,
        &download_path,
        &["--header", &guest.basic, "--header", "Range: bytes=3-11"],
        &headers_file,
    );
    assert_eq!(status, 206);
    assert_eq!(part, contents[3..12].to_vec());
    assert_eq!(
        header_value(&headers, "Content-Range"),
        Some(format!("bytes 3-11/{}", contents.len()).as_str())
    );
    let (status, part, _) = fetch(
        &base,
        &download_path,
        &["--header", &guest.basic, "--header", "Range: bytes=-5"],
        &headers_file,
    );
    assert_eq!(status, 206);
    assert_eq!(part, contents[contents.len() - 5..].to_vec());
    let (status, _, _) = fetch(
        &base,
        &download_path,
        &[
            "--header",
            &guest.basic,
            "--header",
            "Range: bytes=999999999999-",
        ],
        &headers_file,
    );
    assert_eq!(status, 416);
    let (status, _, headers) = fetch(
        &base,
        &download_path,
        &["--header", &guest.basic, "--head"],
        &headers_file,
    );
    assert_eq!(status, 200);
    assert_eq!(
        header_value(&headers, "Content-Length"),
        Some(contents.len().to_string().as_str())
    );
    let (status, _, _) = fetch(
        &base,
        &download_path,
        &["--header", &outside.basic],
        &headers_file,
    );
    assert_eq!(status, 404);
    let swapped = download.replace("/content.git/", "/other.git/");
    let (status, _, _) = fetch(
        &base,
        swapped.strip_prefix(&base).unwrap(),
        &["--header", &owner.basic],
        &headers_file,
    );
    assert_eq!(status, 404);
    // A fresh upload goes through guest-denied, wrong-size-rejected, concurrent
    // and verified stages in order.
    let mut fresh = vec![0u8; 32768];
    rand::rng().fill_bytes(&mut fresh);
    let descriptor = json!({"oid": sha256_hex(&fresh), "size": fresh.len()});
    let (status, body) = batch(&base, "content", &owner.basic, "upload", &descriptor);
    assert_eq!(status, 200);
    let actions = serde_json::from_slice::<Value>(&body).unwrap()["objects"][0]["actions"].clone();
    let put = actions["upload"]["href"].as_str().unwrap().to_owned();
    let put_path = put.strip_prefix(&base).unwrap().to_owned();
    fs::write(root.join("fresh.bin"), &fresh).unwrap();
    let fresh_file = format!("@{}", root.join("fresh.bin").display());
    let (status, _) = request_bytes(
        &base,
        &put_path,
        &[
            "--request",
            "PUT",
            "--header",
            &guest.basic,
            "--data-binary",
            &fresh_file,
        ],
    );
    assert_eq!(status, 403);
    fs::write(root.join("wrong.bin"), vec![b'x'; fresh.len()]).unwrap();
    let wrong_file = format!("@{}", root.join("wrong.bin").display());
    let (status, _) = request_bytes(
        &base,
        &put_path,
        &[
            "--request",
            "PUT",
            "--header",
            &owner.basic,
            "--data-binary",
            &wrong_file,
        ],
    );
    assert_eq!(status, 400);
    let verify_path = actions["verify"]["href"]
        .as_str()
        .unwrap()
        .strip_prefix(&base)
        .unwrap()
        .to_owned();
    let (status, _) = post_json(&base, &verify_path, &owner.basic, &descriptor);
    assert_eq!(status, 404);
    let (tx, rx) = mpsc::channel();
    let mut handles = Vec::new();
    for _ in 0..3 {
        let tx = tx.clone();
        let base = base.clone();
        let auth = owner.basic.clone();
        let route = put_path.clone();
        let data = fresh_file.clone();
        handles.push(thread::spawn(move || {
            let (status, _) = request_bytes(
                &base,
                &route,
                &[
                    "--request",
                    "PUT",
                    "--header",
                    &auth,
                    "--data-binary",
                    &data,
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
    assert_eq!(codes, vec![200, 200, 200]);
    let (status, _) = post_json(&base, &verify_path, &owner.basic, &descriptor);
    assert_eq!(status, 200);
    let mismatch = json!({"oid": sha256_hex(&fresh), "size": 19});
    let (status, _) = post_json(&base, &verify_path, &owner.basic, &mismatch);
    assert_eq!(status, 422);
    owner_api.expect("DELETE", member, None, 204);
    let (status, _, _) = fetch(
        &base,
        &download_path,
        &["--header", &guest.basic],
        &headers_file,
    );
    assert_eq!(status, 404);
    owner_api.expect("PUT", member, Some(json!({"role": "reader"})), 204);
    // A plain client committing a pointer whose object never arrived blocks the
    // push; uploading the object makes the same push succeed.
    let plain = root.join("plain-client");
    fs::create_dir(&plain).unwrap();
    git_at(&plain, &["init", "--template=", "-b", "topic"]);
    let payload = b"payload available only after transfer";
    let payload_oid = sha256_hex(payload);
    fs::write(
        plain.join("model.pointer"),
        format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{payload_oid}\nsize {}\n",
            payload.len()
        ),
    )
    .unwrap();
    git_at(&plain, &["add", "model.pointer"]);
    git_at(&plain, &["commit", "-m", "Introduce referenced object"]);
    git_at(&plain, &["tag", "pointer-release"]);
    let other_remote = format!("{base}/alice/other.git");
    let mut denied = http(&plain, "alice", &owner_token);
    denied.args(["push", &other_remote, "topic", "refs/tags/pointer-release"]);
    let output = denied.output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("missing LFS object"), "{stderr}");
    let mut command = http(&plain, "alice", &owner_token);
    command.args(["ls-remote", &other_remote]);
    let heads = String::from_utf8(checked(&mut command)).unwrap();
    assert_eq!(heads, "");
    let (status, body) = batch(
        &base,
        "other",
        &owner.basic,
        "upload",
        &json!({"oid": payload_oid, "size": payload.len()}),
    );
    assert_eq!(status, 200);
    let actions = serde_json::from_slice::<Value>(&body).unwrap()["objects"][0]["actions"].clone();
    let href = actions["upload"]["href"].as_str().unwrap().to_owned();
    fs::write(root.join("payload.bin"), payload).unwrap();
    let payload_file = format!("@{}", root.join("payload.bin").display());
    let (status, _) = request_bytes(
        &base,
        href.strip_prefix(&base).unwrap(),
        &[
            "--request",
            "PUT",
            "--header",
            &owner.basic,
            "--data-binary",
            &payload_file,
        ],
    );
    assert_eq!(status, 200);
    let mut command = http(&plain, "alice", &owner_token);
    command.args(["push", &other_remote, "topic", "refs/tags/pointer-release"]);
    checked(&mut command);
    let mut command = http(&plain, "alice", &owner_token);
    command.args(["ls-remote", &other_remote]);
    let heads = String::from_utf8(checked(&mut command)).unwrap();
    assert!(heads.contains("refs/tags/pointer-release"), "{heads}");
    // An upload interrupted mid-body leaves a staging file the restart reclaims.
    let lost = json!({"oid": sha256_hex(b"interrupted"), "size": 100000});
    let (status, body) = batch(&base, "content", &owner.basic, "upload", &lost);
    assert_eq!(status, 200);
    let target = serde_json::from_slice::<Value>(&body).unwrap()["objects"][0]["actions"]["upload"]
        ["href"]
        .as_str()
        .unwrap()
        .to_owned();
    let (authority, path) = target.split_once("://").unwrap().1.split_once('/').unwrap();
    let mut stream = TcpStream::connect(authority).unwrap();
    let auth_header = fs::read_to_string(owner.basic.strip_prefix('@').unwrap()).unwrap();
    let head = format!(
        "PUT /{path} HTTP/1.1\r\nHost: {authority}\r\n{}\r\nContent-Length: 100000\r\n\r\npartial",
        auth_header.trim_end()
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.flush().unwrap();
    let stage = root_db.join("repos/.forge-lfs-incoming");
    wait_for(30, "the interrupted upload to stage", || {
        staged(&stage).then_some(())
    });
    app.0.kill().unwrap();
    app.0.wait().unwrap();
    drop(stream);
    let (restarted, restarted_base) =
        serve_with_args(postgres.forge(), &root_db, &["--ssh-listen", "127.0.0.1:0"]);
    assert!(!staged(&stage), "the restart left a stale upload behind");
    let (status, body) = batch(&restarted_base, "content", &owner.basic, "download", &lost);
    assert_eq!(status, 200);
    let row = serde_json::from_slice::<Value>(&body).unwrap()["objects"][0].clone();
    assert_eq!(row["error"]["code"], json!(404));
    drop(restarted);
    let snapshot = root.join("snapshot");
    let mut backup = postgres.forge();
    backup
        .args(["backup", "--repos"])
        .arg(root_db.join("repos"))
        .arg("--destination")
        .arg(&snapshot);
    checked(&mut backup);
    // The restored instance serves the same bytes, the same lock and a full audit.
    let restored_dir = root.join("restored");
    fs::create_dir(&restored_dir).unwrap();
    let restored_db = Postgres::start(&restored_dir);
    let mut restore = restored_db.forge();
    restore
        .args(["restore", "--source"])
        .arg(&snapshot)
        .arg("--repos")
        .arg(restored_dir.join("repos"));
    checked(&mut restore);
    let (restored_app, restored_base) = serve_with_args(
        restored_db.forge(),
        &restored_dir,
        &["--ssh-listen", "127.0.0.1:0"],
    );
    let (status, body) = request_bytes(
        &restored_base,
        "/alice/locks.git/info/lfs/locks",
        &[
            "--header",
            &owner.basic,
            "--header",
            "Accept: application/vnd.git-lfs+json",
        ],
    );
    assert_eq!(status, 200);
    let restored_locks = serde_json::from_slice::<Value>(&body).unwrap()["locks"].clone();
    assert_eq!(restored_locks, json!([saved_lock]));
    let restored_clone = root.join("restored-clone");
    let mut command = http(&restored_dir, "guest", &guest_token);
    command.args([
        "clone",
        &format!("{restored_base}/alice/content.git"),
        restored_clone.to_str().unwrap(),
    ]);
    checked(&mut command);
    assert_eq!(
        fs::read(restored_clone.join("asset.bin")).unwrap(),
        contents
    );
    let mut command = http(&restored_clone, "guest", &guest_token);
    command.args(["lfs", "fsck"]);
    checked(&mut command);
    let repos = restored_dir.join("repos");
    let lfs_check = || -> Command {
        let mut command = restored_db.forge();
        command
            .args(["check-lfs", "--repos"])
            .arg(&repos)
            .arg("--owner")
            .arg("alice")
            .arg("--name")
            .arg("content");
        command
    };
    let report = String::from_utf8(checked(&mut lfs_check())).unwrap();
    assert!(report.contains("3 stored objects"), "{report}");
    assert!(report.contains("2 reachable pointer blobs"), "{report}");
    let mut stored = None;
    for project in fs::read_dir(&repos).unwrap() {
        let candidate = project
            .unwrap()
            .path()
            .join("forge-lfs")
            .join(&oid[..2])
            .join(&oid[2..]);
        if candidate.is_file() {
            stored = Some(candidate);
            break;
        }
    }
    let stored = stored.expect("the stored LFS object");
    fs::write(&stored, vec![b'x'; contents.len()]).unwrap();
    let output = lfs_check().output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("checksum mismatch"), "{stderr}");
    let parked = root.join("removed-object");
    fs::rename(&stored, &parked).unwrap();
    let output = lfs_check().output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("missing LFS object"), "{stderr}");
    drop(restored_app);
}
