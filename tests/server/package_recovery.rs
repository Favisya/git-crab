// Ported from tests/package_recovery.py: registry grants, concurrent publishing,
// job-token expiry and verified offline restore. The driver's optional Chromium
// download step has no protocol counterpart and is not ported.
use super::{Api, GitAccount, Postgres, checked, request, request_bytes, serve, wait_for};
use rand::Rng;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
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

// The driver's raw() helper: optional PRIVATE-TOKEN / JOB-TOKEN headers and an
// octet-stream PUT body. The body goes through a file so random bytes survive.
fn blob(
    root: &Path,
    base: &str,
    path: &str,
    tag: &str,
    token: Option<&str>,
    job: Option<&str>,
    body: Option<&[u8]>,
) -> (u16, Vec<u8>) {
    let token_header = token.map(|value| format!("PRIVATE-TOKEN: {value}"));
    let job_header = job.map(|value| format!("JOB-TOKEN: {value}"));
    let mut options: Vec<&str> = vec!["--request", if body.is_some() { "PUT" } else { "GET" }];
    if let Some(header) = token_header.as_deref() {
        options.push("--header");
        options.push(header);
    }
    if let Some(header) = job_header.as_deref() {
        options.push("--header");
        options.push(header);
    }
    let body_arg = body.map(|bytes| {
        let file = root.join(format!("{tag}.bin"));
        fs::write(&file, bytes).unwrap();
        format!("@{}", file.display())
    });
    if let Some(data) = &body_arg {
        options.push("--header");
        options.push("Content-Type: application/octet-stream");
        options.push("--data-binary");
        options.push(data);
    }
    request_bytes(base, path, &options)
}

// Every uploaded file and the storage blob stay readable byte-for-byte for the
// reader, while an outsider stays out of the private project's registry.
fn check_blobs(
    root: &Path,
    base: &str,
    scope: &str,
    (reader, outsider): (&str, &str),
    snapshots: &[(i64, Vec<u8>)],
    pkg: i64,
    stored: &[u8],
) {
    for (id, data) in snapshots {
        let (status, body) = blob(
            root,
            base,
            &format!("{scope}/packages/{pkg}/package_files/{id}/download"),
            "download",
            Some(reader),
            None,
            None,
        );
        assert_eq!(status, 200);
        assert_eq!(body, *data);
    }
    let storage = format!("{scope}/packages/generic/tool/1/storage/archive.bin");
    let (status, body) = blob(root, base, &storage, "download", Some(reader), None, None);
    assert_eq!(status, 200);
    assert_eq!(body, stored);
    let (status, _) = blob(root, base, &storage, "download", Some(outsider), None, None);
    assert!(
        matches!(status, 403 | 404),
        "unexpected outsider status {status}"
    );
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn package_recovery_grants_concurrent_publishes_and_offline_restore() {
    let temp = tempfile::Builder::new()
        .prefix("package-recovery-")
        .tempdir()
        .unwrap();
    let root = temp.path();
    let source = root.join("source");
    fs::create_dir(&source).unwrap();
    let postgres = Postgres::start(&source);
    let (app, base) = serve(postgres.forge(), &source);
    let owner_token = create_user(&postgres, "owner");
    let reader_token = create_user(&postgres, "reader");
    let writer_token = create_user(&postgres, "writer");
    let outsider_token = create_user(&postgres, "outsider");
    let owner = GitAccount::with_token(root, &base, "owner", &owner_token);
    let reader = GitAccount::with_token(root, &base, "reader", &reader_token);
    let writer = GitAccount::with_token(root, &base, "writer", &writer_token);
    let owner_api = Api::new(&base, &owner);
    let reader_api = Api::new(&base, &reader);
    let writer_api = Api::new(&base, &writer);
    let project = |name: &str, visibility: &str| -> Value {
        let body = owner_api.expect(
            "POST",
            "/api/v4/projects",
            Some(json!({"name": name, "visibility": visibility, "initialize_with_readme": true})),
            201,
        );
        serde_json::from_str(&body).unwrap()
    };
    let demo = project("registry", "private");
    let other = project("other", "private");
    let public = project("public-registry", "public");
    let demo_id = demo["id"].as_i64().unwrap();
    let other_id = other["id"].as_i64().unwrap();
    let public_id = public["id"].as_i64().unwrap();
    let scope = format!("/api/v4/projects/{demo_id}");
    // The compatibility member routes add the two collaborators.
    owner_api.expect(
        "PUT",
        "/api/projects/owner/registry/members/reader",
        Some(json!({"role": "reader"})),
        204,
    );
    owner_api.expect(
        "PUT",
        "/api/projects/owner/registry/members/writer",
        Some(json!({"role": "writer"})),
        204,
    );
    let target = format!("{scope}/packages/generic/tool/1/");
    let storage = format!("{target}storage/archive.bin");
    let mut stored = vec![0u8; 16389];
    rand::rng().fill_bytes(&mut stored);
    // Only the writer may upload; anonymous uploads are rejected outright.
    let (status, _) = blob(
        root,
        &base,
        &storage,
        "body",
        Some(&reader_token),
        None,
        Some(&stored),
    );
    assert_eq!(status, 403);
    let (status, _) = blob(
        root,
        &base,
        &storage,
        "body",
        Some(&writer_token),
        None,
        Some(&stored),
    );
    assert_eq!(status, 201);
    let (status, _) = blob(root, &base, &storage, "body", None, None, Some(&stored));
    assert!(
        matches!(status, 401 | 403 | 404),
        "unexpected anonymous status {status}"
    );
    // Six managers publish different bytes under one filename at the same time.
    let payloads: Vec<Vec<u8>> = (0..6)
        .map(|index| {
            let mut data = vec![0u8; 257 + index];
            rand::rng().fill_bytes(&mut data);
            data
        })
        .collect();
    for (index, payload) in payloads.iter().enumerate() {
        fs::write(root.join(format!("payload{index}.bin")), payload).unwrap();
    }
    let (tx, rx) = mpsc::channel();
    let payload_root = root.to_path_buf();
    let mut handles = Vec::new();
    for index in 0..payloads.len() {
        let tx = tx.clone();
        let base = base.clone();
        let payload_root = payload_root.clone();
        let token_header = format!("PRIVATE-TOKEN: {writer_token}");
        let route = format!("{target}same.bin?select=package_file");
        handles.push(thread::spawn(move || {
            let data = format!(
                "@{}",
                payload_root.join(format!("payload{index}.bin")).display()
            );
            let mut options: Vec<&str> = vec!["--request", "PUT"];
            options.push("--header");
            options.push(&token_header);
            options.push("--header");
            options.push("Content-Type: application/octet-stream");
            options.push("--data-binary");
            options.push(&data);
            let (status, body) = request_bytes(&base, &route, &options);
            tx.send((status, String::from_utf8(body).unwrap())).unwrap()
        }));
    }
    drop(tx);
    for handle in handles {
        handle.join().unwrap();
    }
    let mut results: Vec<(u16, String)> = Vec::new();
    while let Ok(sent) = rx.recv() {
        results.push(sent);
    }
    assert_eq!(results.len(), 6);
    let mut snapshots: Vec<(i64, Vec<u8>)> = Vec::new();
    for (status, body) in results {
        assert_eq!(status, 200, "{body}");
        let value: Value = serde_json::from_str(&body).unwrap();
        let sha = value["file_sha256"].as_str().unwrap();
        let payload = payloads
            .iter()
            .find(|payload| sha256_hex(payload) == sha)
            .unwrap_or_else(|| panic!("unknown upload digest {sha}"));
        snapshots.push((value["id"].as_i64().unwrap(), payload.clone()));
    }
    let mut ids: Vec<i64> = snapshots.iter().map(|(id, _)| *id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 6, "concurrent uploads collided");
    // The package list is visible to the reader but offers no delete link.
    let rows: Vec<Value> =
        serde_json::from_str(&reader_api.expect("GET", &format!("{scope}/packages"), None, 200))
            .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0]["_links"].get("delete_api_path").is_none());
    let pkg = rows[0]["id"].as_i64().unwrap();
    writer_api.expect("DELETE", &format!("{scope}/packages/{pkg}"), None, 403);
    check_blobs(
        root,
        &base,
        &scope,
        (&reader_token, &outsider_token),
        &snapshots,
        pkg,
        &stored,
    );
    // A public project's blob is readable anonymously, writable only by members.
    let public_scope = format!("/api/v4/projects/{public_id}/packages/generic/public/1/readme");
    let (status, _) = blob(
        root,
        &base,
        &public_scope,
        "body",
        Some(&owner_token),
        None,
        Some(b"release notes"),
    );
    assert_eq!(status, 201);
    let (status, body) = blob(root, &base, &public_scope, "body", None, None, None);
    assert_eq!(status, 200);
    assert_eq!(body, b"release notes");
    let (status, _) = blob(
        root,
        &base,
        &public_scope,
        "body",
        Some(&outsider_token),
        None,
        Some(b"new"),
    );
    assert_eq!(status, 403);
    // The package is invisible from another project.
    owner_api.expect(
        "GET",
        &format!("/api/v4/projects/{other_id}/packages/{pkg}/package_files"),
        None,
        404,
    );
    // A publishing pipeline lets the job token exercise its actor's registry rights.
    let commit = json!({"branch": "job", "start_branch": "main", "commit_message": "Publishing identity",
        "actions": [{"action": "create", "file_path": ".gitlab-ci.yml", "content": "publish: {script: echo publishing}"}]});
    owner_api.expect(
        "POST",
        &format!("{scope}/repository/commits"),
        Some(commit),
        201,
    );
    wait_for(20, "the publishing job to appear", || {
        let body = owner_api.expect("GET", &format!("{scope}/jobs"), None, 200);
        let jobs: Vec<Value> = serde_json::from_str(&body).unwrap();
        (!jobs.is_empty()).then_some(())
    });
    let pipeline: Value = serde_json::from_str(&writer_api.expect(
        "POST",
        &format!("{scope}/pipeline"),
        Some(json!({"ref": "job"})),
        201,
    ))
    .unwrap();
    let pipeline_id = pipeline["id"].as_i64().unwrap();
    // The original push pipeline is removed from the pending queue.
    let pushes: Vec<Value> = serde_json::from_str(&owner_api.expect(
        "GET",
        &format!("{scope}/pipelines?ref=job"),
        None,
        200,
    ))
    .unwrap();
    for row in pushes {
        if row["id"].as_i64().unwrap() != pipeline_id {
            owner_api.expect(
                "POST",
                &format!("{scope}/pipelines/{}/cancel", row["id"].as_i64().unwrap()),
                None,
                200,
            );
        }
    }
    let runner: Value = serde_json::from_str(&owner_api.expect(
        "POST",
        "/api/v4/user/runners",
        Some(json!({"runner_type": "project_type", "project_id": demo_id, "run_untagged": true})),
        201,
    ))
    .unwrap();
    let payload = json!({"token": runner["token"], "system_id": "s_123456789012"}).to_string();
    let (status, body) = request(
        &base,
        "/api/v4/jobs/request",
        &["--request", "POST", "--json", &payload],
    );
    assert_eq!(status, 201, "{body}");
    let job: Value = serde_json::from_str(&body).unwrap();
    let credential = job["token"].as_str().unwrap().to_owned();
    let job_id = job["id"].as_i64().unwrap();
    assert_eq!(job["job_info"]["pipeline_id"], json!(pipeline_id));
    let from_job = format!("{target}from-job");
    let (status, _) = blob(
        root,
        &base,
        &from_job,
        "body",
        None,
        Some(&credential),
        Some(b"job"),
    );
    assert_eq!(status, 201);
    let (status, body) = blob(
        root,
        &base,
        &public_scope,
        "body",
        None,
        Some(&credential),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(body, b"release notes");
    // Demoting the pipeline actor takes the job token's write grant with it.
    owner_api.expect(
        "PUT",
        "/api/projects/owner/registry/members/writer",
        Some(json!({"role": "reader"})),
        204,
    );
    let (status, _) = blob(
        root,
        &base,
        &from_job,
        "body",
        None,
        Some(&credential),
        Some(b"denied"),
    );
    assert_eq!(status, 403);
    let (status, body) = blob(
        root,
        &base,
        &from_job,
        "body",
        None,
        Some(&credential),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(body, b"job");
    owner_api.expect("POST", &format!("{scope}/jobs/{job_id}/cancel"), None, 201);
    let (status, _) = blob(
        root,
        &base,
        &from_job,
        "body",
        None,
        Some(&credential),
        None,
    );
    assert!(
        matches!(status, 401 | 403 | 404),
        "the cancelled job kept its token: {status}"
    );
    // A verified backup restores the registry grants, bytes and roles offline.
    drop(app);
    let backup_dir = root.join("backup");
    let mut backup = postgres.forge();
    backup
        .args(["backup", "--repos"])
        .arg(source.join("repos"))
        .arg("--destination")
        .arg(&backup_dir);
    checked(&mut backup);
    let mut verify = Command::new(env!("CARGO_BIN_EXE_forge-server"));
    verify
        .args(["verify-backup", "--source"])
        .arg(&backup_dir)
        .arg("--git-fsck");
    checked(&mut verify);
    drop(postgres);
    let restored_dir = root.join("restored");
    fs::create_dir(&restored_dir).unwrap();
    let restored_db = Postgres::start(&restored_dir);
    let mut restore = restored_db.forge();
    restore
        .args(["restore", "--source"])
        .arg(&backup_dir)
        .arg("--repos")
        .arg(restored_dir.join("repos"));
    checked(&mut restore);
    let (restored_app, restored_base) = serve(restored_db.forge(), &restored_dir);
    check_blobs(
        root,
        &restored_base,
        &scope,
        (&reader_token, &outsider_token),
        &snapshots,
        pkg,
        &stored,
    );
    let (status, body) = blob(
        root,
        &restored_base,
        &public_scope,
        "body",
        None,
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(body, b"release notes");
    let (status, _) = blob(
        root,
        &restored_base,
        &from_job,
        "body",
        None,
        Some(&credential),
        None,
    );
    assert!(
        matches!(status, 401 | 403 | 404),
        "the restored instance revived a cancelled job token: {status}"
    );
    let (status, _) = blob(
        root,
        &restored_base,
        &format!("{target}after-restore"),
        "body",
        Some(&writer_token),
        None,
        Some(b"new"),
    );
    assert_eq!(status, 403);
    drop(restored_app);
}
