use super::{
    Postgres, checked,
    deploy_keys::{api, auth_for},
    request, serve,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256, Sha512};
use std::{fs, path::Path};

fn release(directory: &Path, id: u64, name: &str, version: &str, tag: &str) -> (Value, Vec<u8>) {
    let filename = format!("{name}-{version}.tgz");
    let manifest = json!({"name":name,"version":version,"dependencies":{"dep":"1.0.0"}});
    let contents = manifest.to_string();
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::default()));
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o644);
    header.set_size(contents.len() as u64);
    tar.append_data(&mut header, "package/package.json", contents.as_bytes())
        .unwrap();
    let bytes = tar.into_inner().unwrap().finish().unwrap();
    let sha1 = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, &bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let integrity = format!("sha512-{}", STANDARD.encode(Sha512::digest(&bytes)));
    let mut manifest = manifest;
    manifest["dist"] = json!({
        "tarball": format!("https://source.example.invalid/registry/{filename}"),
        "shasum":sha1,
        "integrity":integrity,
    });
    fs::write(directory.join(format!("{id}.bin")), &bytes).unwrap();
    let row = json!({
        "project_id":77,"id":id,"creator_id":9,
        "name":name,"version":version,"package_type":"npm","status":"default",
        "created_at":"2026-01-02T03:04:05Z",
        "files":[{
            "id":id,"package_id":id,"path":filename,"file_name":filename,
            "created_at":"2026-01-02T03:04:05Z",
            "size":bytes.len(),"file_sha256":format!("{:x}",Sha256::digest(&bytes)),
            "file_sha1":sha1,
        }],
        "npm":{"manifest":manifest,"tags":[tag]},
    });
    (row, bytes)
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn imports_npm_versions_with_verified_tarballs_and_tags() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let raw_token = checked(db.forge().args(["create-user", "owner"]));
    let credential = root.path().join("credential");
    let basic = STANDARD.encode(format!(
        "owner:{}",
        str::from_utf8(&raw_token).unwrap().trim()
    ));
    fs::write(&credential, format!("Authorization: Basic {basic}\n")).unwrap();
    let auth = format!("@{}", credential.display());
    let (app, base) = serve(db.forge(), root.path());
    let (status, response) = request(
        &base,
        "/api/v4/projects",
        &[
            "--header",
            &auth,
            "--header",
            "Content-Type: application/json",
            "--data",
            r#"{"name":"archive"}"#,
        ],
    );
    assert_eq!(status, 201, "{response}");
    let project = serde_json::from_str::<Value>(&response).unwrap()["id"]
        .as_u64()
        .unwrap();
    drop(app);
    let packages = format!("/api/v4/projects/{project}/packages");
    let registry = format!("{packages}/npm/fixture");
    let users = root.path().join("users.tsv");
    fs::write(&users, "9\towner\n").unwrap();
    let source = root.path().join("npm.ndjson");
    let (first, tarball) = release(root.path(), 42, "fixture", "1.0.0", "latest");
    let (second, _) = release(root.path(), 43, "fixture", "2.0.0-beta.1", "beta");
    let import = || {
        let mut command = db.forge();
        command
            .args([
                "import-npm-packages",
                "--owner",
                "owner",
                "--name",
                "archive",
                "--source-project",
                "77",
                "--source-instance",
                "ce",
            ])
            .arg("--source")
            .arg(&source)
            .arg("--users")
            .arg(&users)
            .arg("--files")
            .arg(root.path())
            .arg("--repos")
            .arg(root.path().join("repos"));
        command
    };
    let mut corrupt = second.clone();
    corrupt["npm"]["manifest"]["dist"]["integrity"] = json!("sha512-incorrect");
    fs::write(&source, format!("{first}\n{corrupt}\n")).unwrap();
    let failed = import().output().unwrap();
    assert!(!failed.status.success());
    let error = str::from_utf8(&failed.stderr).unwrap();
    assert!(error.contains("tarball integrity"), "{error}");
    let (app, base) = serve(db.forge(), root.path());
    let (status, body) = request(&base, &packages, &["--header", &auth]);
    assert_eq!(
        (status, serde_json::from_str::<Value>(&body).unwrap()),
        (200, json!([]))
    );
    drop(app);

    fs::write(&source, format!("{first}\n{second}\n")).unwrap();
    let created: Value = serde_json::from_slice(&checked(&mut import())).unwrap();
    let repeated: Value = serde_json::from_slice(&checked(&mut import())).unwrap();
    for (first, repeated) in created["packages"]
        .as_array()
        .unwrap()
        .iter()
        .zip(repeated["packages"].as_array().unwrap())
    {
        assert_eq!(first["action"], "created");
        assert_eq!(repeated["action"], "unchanged");
        assert_eq!(first["package_id"], repeated["package_id"]);
        assert_eq!(first["files"], repeated["files"]);
    }

    let (app, base) = serve(db.forge(), root.path());
    let (status, body) = request(&base, &registry, &["--header", &auth]);
    assert_eq!(status, 200, "{body}");
    let metadata: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        metadata["dist-tags"],
        json!({"latest":"1.0.0","beta":"2.0.0-beta.1"})
    );
    let manifest = &metadata["versions"]["1.0.0"];
    assert_eq!(manifest["dependencies"], json!({"dep":"1.0.0"}));
    assert_eq!(
        manifest["dist"]["shasum"],
        first["npm"]["manifest"]["dist"]["shasum"]
    );
    let download = format!("{base}{registry}/-/fixture-1.0.0.tgz");
    assert_eq!(manifest["dist"]["tarball"], download);
    let actual = checked(std::process::Command::new("curl").args([
        "--fail",
        "--silent",
        "--noproxy",
        "*",
        "--header",
        &auth,
        &download,
    ]));
    assert_eq!(actual, tarball);

    let tag = format!("{packages}/npm/-/package/fixture/dist-tags/latest");
    let (status, body) = request(
        &base,
        &tag,
        &[
            "--header",
            &auth,
            "--request",
            "PUT",
            "--data",
            r#""2.0.0-beta.1""#,
        ],
    );
    assert_eq!(status, 204, "{body}");
    drop(app);
    let failed = import().output().unwrap();
    assert!(!failed.status.success());
    let error = str::from_utf8(&failed.stderr).unwrap();
    assert!(error.contains("target npm dist-tags changed"), "{error}");
    let (_app, base) = serve(db.forge(), root.path());
    let (status, body) = request(&base, &registry, &["--header", &auth]);
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["dist-tags"]["latest"],
        "2.0.0-beta.1"
    );

    let (status, body) = request(
        &base,
        &registry,
        &[
            "--header",
            &auth,
            "--header",
            "npm-command: deprecate",
            "--request",
            "PUT",
            "--data",
            r#"{"name":"fixture","versions":{"1.0.0":{"deprecated":"Use the next release"}}}"#,
        ],
    );
    assert_eq!(status, 200, "{body}");
    let (status, body) = request(
        &base,
        &format!("{packages}?status=deprecated"),
        &["--header", &auth],
    );
    assert_eq!(status, 200, "{body}");
    let rows: Vec<Value> = serde_json::from_str(&body).unwrap();
    assert_eq!(rows.len(), 1);
    let link = rows[0]["_links"]["web_path"].as_str().unwrap();
    let (status, page) = request(&base, link, &["--header", &auth]);
    assert_eq!(status, 200);
    assert!(page.contains(r#"data-page="projects:packages:packages:index""#));
    assert!(page.contains(r#"id="js-vue-packages-list""#));
    assert!(page.contains(r#"data-endpoint="/owner/archive/-/packages""#));
    assert_eq!(request(&base, link, &[]).0, 404);
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn scoped_npm_versions_are_unique_and_tag_moves_preserve_cross_project_precedence() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "owner");
    let mut command = db.forge();
    command.env("FORGE_NPM_ALLOW_PACKAGES_IN_MULTIPLE_PROJECTS", "true");
    let (_app, base) = serve(command, root.path());
    let create = |path: &str, body| api(&base, path, &owner, "POST", Some(body), 201);
    let group = create(
        "/api/v4/groups",
        json!({"name":"widgets","path":"widgets","visibility":"public"}),
    );
    let project = |name, visibility| {
        let body = json!({"name":name,"namespace_id":group["id"],"visibility":visibility});
        let project = create("/api/v4/projects", body);
        format!("/api/v4/projects/{}", project["id"])
    };
    let public = project("shared", "public");
    let private = project("restricted", "private");
    let name = "@widgets/fixture";
    let publish = |project: &str, id, version, tag, status| {
        let (package, bytes) = release(root.path(), id, name, version, tag);
        let body = json!({
            "name": name, "versions": { (version): &package["npm"]["manifest"] },
            "dist-tags": { (tag): version },
            "_attachments": { (format!("{name}-{version}.tgz")): {
                "length": bytes.len(), "data": STANDARD.encode(bytes)
            }}
        });
        api(
            &base,
            &format!("{project}/packages/npm/@widgets%2Ffixture"),
            &owner,
            "PUT",
            Some(body),
            status,
        );
    };
    publish(&public, 1, "1.0.0", "latest", 200);
    publish(&public, 2, "1.1.0", "next", 200);
    publish(&private, 3, "1.0.0", "latest", 409);
    publish(&private, 4, "2.0.0", "latest", 200);

    let tag = format!("{public}/packages/npm/-/package/@widgets%2Ffixture/dist-tags/latest");
    let move_tag = || api(&base, &tag, &owner, "PUT", Some(json!("1.1.0")), 204);
    move_tag();
    let metadata = "/api/v4/packages/npm/@widgets%2Ffixture";
    let combined = || api(&base, metadata, &owner, "GET", None, 200);
    let all = combined();
    assert_eq!(all["versions"].as_object().unwrap().len(), 3);
    assert_eq!(all["dist-tags"]["latest"], "2.0.0");
    api(
        &base,
        &private,
        &owner,
        "PUT",
        Some(json!({"package_registry_access_level": "public"})),
        200,
    );
    let (status, body) = request(&base, metadata, &[]);
    assert_eq!(status, 200, "{body}");
    let anonymous: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(anonymous["dist-tags"]["latest"], "1.1.0");
    assert!(anonymous["versions"].get("2.0.0").is_none());
    api(&base, &tag, &owner, "DELETE", None, 204);
    move_tag();
    assert_eq!(combined()["dist-tags"]["latest"], "1.1.0");

    // A lockfile can retain the private tarball URL after package deletion.
    // Only the exact pending file should suppress normal npm forwarding.
    let url = all["versions"]["2.0.0"]["dist"]["tarball"]
        .as_str()
        .unwrap();
    let path = url.strip_prefix(&base).unwrap();
    let expired = ["-H", "Authorization: Bearer glcbt-no-active-job"];
    assert_eq!(request(&base, path, &expired).0, 404);
    let npm = format!("{private}/packages/npm/@widgets%2Ffixture");
    assert_eq!(request(&base, &npm, &expired).0, 401);
    let packages = format!("{private}/packages");
    let catalog = api(&base, &packages, &owner, "GET", None, 200);
    let package = format!("{packages}/{}", catalog[0]["id"]);
    api(&base, &package, &owner, "DELETE", None, 204);
    let auth = format!("@{}", owner.path().display());
    assert_eq!(request(&base, path, &["-H", &auth]).0, 404);
    let absent = format!("{private}/packages/npm/@widgets/fixture/-/missing.tgz");
    assert_eq!(request(&base, &absent, &["-H", &auth]).0, 302);
}
