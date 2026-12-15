use super::{
    Postgres, checked,
    deploy_keys::{api, auth_for},
    request, serve,
};
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Write};

fn chart(metadata: &str) -> Vec<u8> {
    let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o644);
    header.set_size(metadata.len() as u64);
    header.set_cksum();
    archive
        .append_data(&mut header, "sample/Chart.yaml", metadata.as_bytes())
        .unwrap();
    archive.into_inner().unwrap().finish().unwrap()
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn private_helm_channels_keep_separate_latest_charts_and_enforce_revocation() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "helm-owner");
    let outsider = auth_for(&db, "helm-outsider");
    let (_app, base) = serve(db.forge(), root.path());
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"charts","visibility":"private"})),
        201,
    );
    let packages = format!("/api/v4/projects/{}/packages", project["id"]);
    let path = format!("{packages}/helm");
    let auth = format!("@{}", owner.path().display());
    let index = format!("{path}/stable/index.yaml");
    assert_eq!(request(&base, &index, &[]).0, 401);
    assert_eq!(
        request(&base, &index, &["-H", "Private-Token: invalid"]).0,
        401
    );
    api(&base, &index, &outsider, "GET", None, 404);
    let metadata = |channel: &str| {
        let (status, yaml) = request(
            &base,
            &format!("{path}/{channel}/index.yaml"),
            &["-H", &auth],
        );
        assert_eq!(status, 200);
        let value: Value = yaml_serde::from_str(&yaml).unwrap();
        assert_eq!(value["apiVersion"], "v1");
        assert_eq!(value["serverInfo"]["contextPath"], path);
        value["entries"].clone()
    };
    let upload = |channel: &str, bytes: &[u8]| {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(bytes).unwrap();
        request(
            &base,
            &format!("{path}/api/{channel}/charts"),
            &[
                "-H",
                &auth,
                "-F",
                &format!("chart=@{};filename=input.tgz", file.path().display()),
            ],
        )
        .0
    };
    let download = |channel: &str| {
        let output = tempfile::NamedTempFile::new().unwrap();
        let status = request(
            &base,
            &format!("{path}/{channel}/charts/sample-1.2.3.tgz"),
            &["-H", &auth, "-o", output.path().to_str().unwrap()],
        )
        .0;
        (status, fs::read(output.path()).unwrap())
    };
    assert_eq!(metadata("stable"), json!({}));
    assert_eq!(upload("stable", b"not an archive"), 400);
    assert_eq!(
        upload(
            "stable",
            &chart("name: sample\nversion: 1.2.3\nappVersion: 1234\n")
        ),
        400
    );
    assert_eq!(metadata("stable"), json!({}));
    assert_eq!(
        upload("stable", &chart("name: sample\nversion: bad\n")),
        400
    );
    assert_eq!(
        upload(
            "stable",
            &chart("name: sample\nversion: 1.2.3\nx: &x [1]\ny: *x\n")
        ),
        400
    );
    let version = |text: &str| {
        chart(&format!(
            "apiVersion: v2\nname: sample\nversion: 1.2.3\ndescription: {text}\nurls: [elsewhere]\n"
        ))
    };
    let stable = version("stable");
    let beta = version("beta");
    assert_eq!(upload("stable", &version("first")), 201);
    assert_eq!(download("beta").0, 404);
    assert_eq!(upload("stable", &stable), 201);
    assert_eq!(upload("beta", &beta), 201);
    for (channel, bytes) in [("stable", &stable), ("beta", &beta)] {
        let entries = metadata(channel);
        assert_eq!(entries["sample"].as_array().unwrap().len(), 1);
        let item = &entries["sample"][0];
        assert_eq!(item["description"], channel);
        assert_eq!(item["digest"], format!("{:x}", Sha256::digest(bytes)));
        assert_eq!(item["urls"], json!(["charts/sample-1.2.3.tgz"]));
        assert_eq!(download(channel), (200, bytes.clone()));
    }
    let list = api(
        &base,
        &format!("{packages}?package_type=helm"),
        &owner,
        "GET",
        None,
        200,
    );
    assert_eq!(list.as_array().unwrap().len(), 1);
    let package = format!("{packages}/{}", list[0]["id"]);
    let files = api(
        &base,
        &format!("{package}/package_files"),
        &owner,
        "GET",
        None,
        200,
    );
    assert_eq!(files.as_array().unwrap().len(), 3);
    api(&base, &package, &owner, "DELETE", None, 204);
    assert_eq!(download("stable").0, 404);
    assert_eq!(metadata("beta"), json!({}));
    assert_eq!(upload("stable", &stable), 201);
    checked(db.forge().args(["rotate-token", "helm-owner"]));
    assert_eq!(request(&base, &index, &["-H", &auth]).0, 401);
    assert_eq!(download("stable").0, 401);
    assert_eq!(upload("beta", &beta), 401);
}
