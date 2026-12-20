// Ported from tests/lfs_import.py: the GitLab manifest export against a
// CE-compatible fixture, the local Git LFS cache import, wrong digest and
// size rejection, an interrupted and a concurrent import, project isolation
// and fresh clones at the current and the historical ref.
use crate::{GitAccount, Postgres, checked, request_bytes, serve};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

fn create_user(postgres: &Postgres, name: &str) -> String {
    String::from_utf8(checked(postgres.forge().args(["create-user", name])))
        .unwrap()
        .trim()
        .to_owned()
}

fn sha256_hex(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn git_env(cwd: &Path, root: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(cwd)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("gitconfig"))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "LFS")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "LFS")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid");
    command
}

fn import_lfs(postgres: &Postgres, name: &str, repos: &Path, source: &Path) -> Command {
    let mut command = postgres.forge();
    command
        .args(["import-lfs", "--owner", "alice", "--name", name, "--repos"])
        .arg(repos)
        .arg("--source")
        .arg(source);
    command
}

// The CE-compatible fixture: legacy links without a repository type export,
// other repository types and another project stay out of the manifest.
fn export_manifest(
    postgres: &Postgres,
    old_oid: &str,
    old_size: usize,
    head_oid: &str,
    head_size: usize,
    foreign: &str,
) -> String {
    let dsn = postgres.dsn.as_str();
    let schema = format!(
        "CREATE SCHEMA source_gitlab;
SET search_path TO source_gitlab;
CREATE TABLE lfs_objects (id bigint, oid text, size bigint);
CREATE TABLE lfs_objects_projects (lfs_object_id bigint, project_id bigint, repository_type smallint);
INSERT INTO lfs_objects VALUES (1, '{old_oid}', {old_size}), (2, '{head_oid}', {head_size}), (3, '{foreign}', 7);
INSERT INTO lfs_objects_projects VALUES (1,123,NULL), (2,123,0), (2,123,NULL),
    (3,123,1), (3,123,2), (3,456,0);
"
    );
    let mut setup = Command::new("psql");
    setup
        .args(["-Xq", "-v", "ON_ERROR_STOP=1", dsn])
        .stdin(Stdio::piped());
    let mut child = setup.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(schema.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/export-lfs-manifest.sql");
    let mut run = Command::new("psql");
    run.args([
        "-Xq",
        "-v",
        "ON_ERROR_STOP=1",
        "-v",
        "project_id=123",
        dsn,
        "-f",
    ])
    .arg(&script)
    .env(
        "PGOPTIONS",
        "-c search_path=source_gitlab -c default_transaction_read_only=on",
    );
    String::from_utf8(checked(&mut run)).unwrap()
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git, git-lfs and curl"]
fn lfs_import_manifest_cache_and_fresh_clones() {
    let temp = tempfile::Builder::new()
        .prefix("forge-import-lfs-")
        .tempdir()
        .unwrap();
    let root = temp.path();
    // The credential fixture authenticates the fresh clones as alice.
    let helper = root.join("credential-test");
    fs::write(
        &helper,
        "#!/bin/sh\nif [ \"$1\" = get ]; then printf \"username=alice\\npassword=%s\\n\" \"$FIXTURE_TOKEN\"; fi\n",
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
    let git_at = |cwd: &Path, args: &[&str]| -> Vec<u8> {
        let mut command = git_env(cwd, root);
        command.args(args);
        checked(&mut command)
    };
    let source = root.join("source");
    fs::create_dir(&source).unwrap();
    git_at(&source, &["init", "-b", "main"]);
    git_at(&source, &["lfs", "track", "*.bin"]);
    let old = b"preserve the historical asset".to_vec();
    let unit = b"large binary for restart\0";
    let big: Vec<u8> = unit
        .iter()
        .copied()
        .cycle()
        .take(unit.len() * 1024 * 1024)
        .collect();
    fs::write(source.join("asset.bin"), &old).unwrap();
    git_at(&source, &["add", "."]);
    git_at(&source, &["commit", "-m", "Old LFS object"]);
    git_at(&source, &["tag", "release-one"]);
    fs::write(source.join("asset.bin"), &big).unwrap();
    git_at(&source, &["commit", "-am", "New LFS object"]);
    let bare = root.join("source.git");
    git_at(
        &source,
        &[
            "clone",
            "--bare",
            source.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    let old_oid = sha256_hex(&old);
    let large_oid = sha256_hex(&big);
    // The local cache keeps a flat layout, the GitLab store a sharded one.
    let cache = source.join(".git/lfs/objects");
    let shared = root.join("gitlab-store");
    let bogus = b"belongs to a different project";
    let foreign = sha256_hex(bogus);
    let shared_path = |oid: &str| shared.join(&oid[..2]).join(&oid[2..4]).join(&oid[4..]);
    for (oid, from_cache) in [
        (old_oid.clone(), true),
        (large_oid.clone(), true),
        (foreign.clone(), false),
    ] {
        let target = shared_path(&oid);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        if from_cache {
            fs::copy(cache.join(&oid[..2]).join(&oid[2..4]).join(&oid), &target).unwrap();
        } else {
            fs::write(&target, bogus).unwrap();
        }
    }
    let postgres = Postgres::start(root);
    let owner_token = create_user(&postgres, "alice");
    let outsider_token = create_user(&postgres, "outsider");
    let (app, base) = serve(postgres.forge(), root);
    let owner = GitAccount::with_token(root, &base, "alice", &owner_token);
    let outsider = GitAccount::with_token(root, &base, "outsider", &outsider_token);
    let repos = root.join("repos");
    for name in ["client", "gitlab"] {
        let mut command = postgres.forge();
        command
            .args([
                "import-repository",
                "--owner",
                "alice",
                "--name",
                name,
                "--repos",
            ])
            .arg(&repos)
            .arg("--source")
            .arg(&bare);
        checked(&mut command);
    }
    let manifest = root.join("authorized.tsv");
    let lines = [
        format!("{old_oid}\t{}\n", old.len()),
        format!("{large_oid}\t{}\n", big.len()),
    ];
    let denied = |command: &mut Command, needle: &str| {
        let output = command.output().unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(needle), "{stderr}");
    };
    let gitlab_import = |command: &mut Command| {
        command
            .args(["--layout", "gitlab", "--manifest"])
            .arg(&manifest);
    };
    let mut without = import_lfs(&postgres, "gitlab", &repos, &shared);
    without.args(["--layout", "gitlab"]);
    denied(&mut without, "--manifest");
    fs::write(&manifest, &lines[0]).unwrap();
    let mut command = import_lfs(&postgres, "gitlab", &repos, &shared);
    gitlab_import(&mut command);
    denied(&mut command, "manifest does not authorize");
    let exported = export_manifest(
        &postgres,
        &old_oid,
        old.len(),
        &large_oid,
        big.len(),
        &foreign,
    );
    let mut expected: Vec<&str> = lines.iter().map(|line| line.trim_end()).collect();
    expected.sort_unstable();
    assert_eq!(exported.lines().collect::<Vec<_>>(), expected);
    fs::write(&manifest, exported.as_bytes()).unwrap();
    let objects = "/alice/gitlab.git/info/lfs/objects/";
    let get = |path: &str, account: &GitAccount| -> (u16, Vec<u8>) {
        request_bytes(&base, path, &["--header", &account.basic])
    };
    let (status, _) = get(&format!("{objects}{old_oid}"), &owner);
    assert_eq!(status, 404);
    // The file has the right length, but its bytes disagree with the Git pointer.
    fs::write(shared_path(&old_oid), vec![b'x'; old.len()]).unwrap();
    let mut command = import_lfs(&postgres, "gitlab", &repos, &shared);
    gitlab_import(&mut command);
    denied(&mut command, "SHA-256 mismatch");
    let (status, _) = get(&format!("{objects}{old_oid}"), &owner);
    assert_eq!(status, 404);
    fs::write(shared_path(&old_oid), b"x").unwrap();
    let mut command = import_lfs(&postgres, "gitlab", &repos, &shared);
    gitlab_import(&mut command);
    denied(&mut command, "size mismatch");
    fs::write(shared_path(&old_oid), &old).unwrap();
    let mut command = import_lfs(&postgres, "gitlab", &repos, &shared);
    gitlab_import(&mut command);
    checked(&mut command);
    let (status, body) = get(&format!("{objects}{old_oid}"), &owner);
    assert_eq!(status, 200);
    assert_eq!(body, old);
    let (status, _) = get(&format!("{objects}{old_oid}"), &outsider);
    assert_eq!(status, 404);
    let (status, _) = get(&format!("{objects}{foreign}"), &owner);
    assert_eq!(status, 404);
    let (status, _) = get(
        &format!("/alice/client.git/info/lfs/objects/{old_oid}"),
        &owner,
    );
    assert_eq!(status, 404);
    // Kill the CLI while it streams the new object; it stays invisible to HTTP.
    let stage = repos.join(".forge-lfs-incoming");
    let mut interrupted = import_lfs(&postgres, "client", &repos, &cache);
    interrupted.stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = interrupted.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut killed = false;
    while Instant::now() < deadline {
        match child.try_wait().unwrap() {
            Some(_) => break,
            None => {
                let copying = fs::read_dir(&stage)
                    .map(|entries| {
                        entries.filter_map(Result::ok).any(|entry| {
                            entry.file_name().to_string_lossy().starts_with("import-")
                                && entry
                                    .metadata()
                                    .map(|meta| meta.len() > 131072)
                                    .unwrap_or(false)
                        })
                    })
                    .unwrap_or(false);
                if copying {
                    child.kill().unwrap();
                    killed = true;
                    break;
                }
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
    let status = child.wait().unwrap();
    assert!(
        killed && !status.success(),
        "did not interrupt the active object copy"
    );
    let (status, _) = get(
        &format!("/alice/client.git/info/lfs/objects/{large_oid}"),
        &owner,
    );
    assert_eq!(status, 404);
    // Two imports race; the loser finds everything already verified.
    let (tx, rx) = mpsc::channel();
    let dsn = postgres.dsn.as_str().to_owned();
    let repos_arg = repos.to_path_buf();
    let cache_arg = cache.to_path_buf();
    let mut handles = Vec::new();
    for _ in 0..2 {
        let tx = tx.clone();
        let dsn = dsn.clone();
        let repos_arg = repos_arg.clone();
        let cache_arg = cache_arg.clone();
        handles.push(thread::spawn(move || {
            let mut command = Command::new(env!("CARGO_BIN_EXE_forge-server"));
            command
                .env("DATABASE_URL", dsn)
                .args([
                    "import-lfs",
                    "--owner",
                    "alice",
                    "--name",
                    "client",
                    "--repos",
                ])
                .arg(repos_arg)
                .arg("--source")
                .arg(cache_arg);
            tx.send(String::from_utf8(checked(&mut command)).unwrap())
                .unwrap()
        }));
    }
    drop(tx);
    for handle in handles {
        handle.join().unwrap();
    }
    let mut outputs: Vec<String> = Vec::new();
    while let Ok(out) = rx.recv() {
        outputs.push(out);
    }
    assert!(
        outputs
            .iter()
            .any(|out| out.contains("0 copied, 2 already verified")),
        "{outputs:?}"
    );
    let leftover = fs::read_dir(&stage)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_string_lossy().starts_with("import-"))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    assert!(leftover.is_empty(), "{leftover:?}");
    // Every project serves the current and the historical object to a fresh clone.
    for name in ["client", "gitlab"] {
        let mut command = postgres.forge();
        command
            .args(["check-lfs", "--owner", "alice", "--name", name, "--repos"])
            .arg(&repos);
        checked(&mut command);
        let copy = root.join(format!("{name}-fresh"));
        let mut command = git_env(root, root);
        command.env("FIXTURE_TOKEN", &owner_token).args([
            "clone",
            &format!("{base}/alice/{name}.git"),
            copy.to_str().unwrap(),
        ]);
        checked(&mut command);
        assert_eq!(fs::read(copy.join("asset.bin")).unwrap(), big);
        let mut command = git_env(&copy, root);
        command
            .env("FIXTURE_TOKEN", &owner_token)
            .args(["checkout", "--detach", "release-one"]);
        checked(&mut command);
        assert_eq!(fs::read(copy.join("asset.bin")).unwrap(), old);
        let mut command = git_env(&copy, root);
        command.args(["lfs", "fsck"]);
        checked(&mut command);
        let mut command = git_env(&copy, root);
        command.args(["fsck", "--full"]);
        checked(&mut command);
    }
    // A damaged stored object is reported, never silently repaired.
    let mut stored = None;
    for project in fs::read_dir(&repos).unwrap() {
        let candidate = project
            .unwrap()
            .path()
            .join("forge-lfs")
            .join(&old_oid[..2])
            .join(&old_oid[2..]);
        if candidate.is_file() {
            stored = Some(candidate);
            break;
        }
    }
    let stored = stored.expect("the stored historical object");
    fs::write(&stored, vec![b'?'; old.len()]).unwrap();
    let mut failures = 0;
    for (name, source) in [("client", &cache), ("gitlab", &shared)] {
        let mut command = import_lfs(&postgres, name, &repos, source);
        if name == "gitlab" {
            gitlab_import(&mut command);
        }
        let output = command.output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !output.status.success() && stderr.contains("verify existing") {
            failures += 1;
        }
    }
    assert_eq!(failures, 1);
    assert_eq!(fs::read(&stored).unwrap(), vec![b'?'; old.len()]);
    drop(app);
}
