use super::{
    Postgres,
    deploy_keys::{api, auth_for},
    request, serve,
};
use serde_json::json;

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn maven_handles_release_and_snapshot_files_and_verifies_checksums() {
    let dir = tempfile::tempdir().unwrap();
    let db = Postgres::start(dir.path());
    let owner = auth_for(&db, "maven-owner");
    let other = auth_for(&db, "maven-other");
    let (_app, base) = serve(db.forge(), dir.path());
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"jars","visibility":"private"})),
        201,
    );
    let packages = format!("/api/v4/projects/{}/packages", project["id"]);
    let root = format!("{packages}/maven/org/example/demo");
    let jar = "1.0/demo-1.0.jar";
    let auth = format!("@{}", owner.path().display());
    let put = |path: &str, data: &str| {
        request(
            &base,
            &format!("{root}/{path}"),
            &["-H", &auth, "-X", "PUT", "--data-binary", data],
        )
        .0
    };
    let get = |path: &str| request(&base, &format!("{root}/{path}"), &["-H", &auth]);
    let url = format!("{root}/{jar}");
    let (status, challenge) = request(&base, &url, &["-i"]);
    assert_eq!(status, 401);
    assert!(challenge.contains("Basic realm=\"GitLab Packages Registry\""));
    assert_eq!(put(jar, "abc"), 200);
    assert_eq!(get(jar), (200, "abc".to_owned()));
    let (status, head) = request(&base, &url, &["-H", &auth, "-I"]);
    assert_eq!(status, 200);
    let sha1 = "a9993e364706816aba3e25717850c26c9cd0d89d";
    let md5 = "900150983cd24fb0d6963f7d28e17f72";
    assert!(
        head.to_ascii_lowercase()
            .contains(&format!("x-checksum-sha1: {sha1}"))
    );
    assert!(
        head.to_ascii_lowercase()
            .contains(&format!("x-checksum-md5: {md5}"))
    );
    assert_eq!(put(&format!("{jar}.sha1"), sha1), 204);
    let (status, response) = request(
        &base,
        &format!("{url}.sha1"),
        &[
            "-H",
            &auth,
            "-i",
            "-X",
            "PUT",
            "--data-binary",
            &format!("{sha1}\n"),
        ],
    );
    assert_eq!(status, 409);
    let (headers, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(
        headers
            .to_ascii_lowercase()
            .contains("content-type: text/plain")
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(body).unwrap(),
        json!({"message":"409 Conflict","error":"409 Conflict"})
    );
    assert_eq!(put(&format!("{jar}.md5"), "ignored"), 200);
    assert_eq!(get(&format!("{jar}.sha1")), (200, sha1.to_owned()));
    assert_eq!(get(&format!("{jar}.md5")), (200, md5.to_owned()));
    assert_eq!(get(&format!("{jar}.sha256")).0, 404);
    assert_eq!(put(&format!("{jar}.sha256"), "client digest"), 200);
    assert_eq!(get(&format!("{jar}.sha256")).1, "client digest");
    assert_eq!(put(jar, "latest"), 200);
    assert_eq!(get(jar).1, "latest");
    assert_eq!(put(&format!("{jar}.sha1"), sha1), 409);
    let snapshot = "2.0-SNAPSHOT/demo-2.0-20260101.123456-1.jar";
    assert_eq!(put(snapshot, "snapshot jar"), 200);
    assert_eq!(
        put("2.0-SNAPSHOT/maven-metadata.xml", "snapshot metadata"),
        200
    );
    assert_eq!(put("maven-metadata.xml", "version list"), 200);
    assert_eq!(get("maven-metadata.xml").1, "version list");
    assert_eq!(
        get("2.0-SNAPSHOT/maven-metadata.xml").1,
        "snapshot metadata"
    );
    assert_eq!(get(snapshot).1, "snapshot jar");
    assert_eq!(put("2.0/invalid%20file.jar", "invalid"), 400);
    assert_eq!(put("2..0/demo.jar", "invalid"), 400);
    assert_eq!(
        request(
            &base,
            &url,
            &["-H", &format!("@{}", other.path().display())]
        )
        .0,
        404
    );
    let list = api(
        &base,
        &format!("{packages}?package_type=maven"),
        &owner,
        "GET",
        None,
        200,
    );
    let release = list
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["version"] == "1.0")
        .unwrap();
    assert_eq!(release["name"], "org/example/demo");
    let path = format!("{packages}/{}", release["id"]);
    let files = api(
        &base,
        &format!("{path}/package_files"),
        &owner,
        "GET",
        None,
        200,
    );
    assert_eq!(files.as_array().unwrap().len(), 3);
    api(&base, &path, &owner, "DELETE", None, 204);
    assert_eq!(get(jar).0, 404);
    assert_eq!(get(&format!("{jar}.sha1")).0, 404);
    assert_eq!(get(snapshot).1, "snapshot jar");
}
