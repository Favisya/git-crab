use super::{
    Postgres, checked,
    deploy_keys::{api, auth_for},
    request, serve,
};
use serde_json::json;
use std::io::Write;

#[test]
#[ignore = "uses a disposable PostgreSQL cluster, git and curl"]
fn private_terraform_discovery_scopes_each_download_and_rechecks_revoked_tokens() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "infra");
    checked(db.forge().args(["grant-instance-admin", "infra"]));
    let (_app, base) = serve(db.forge(), root.path());
    let user = api(&base, "/api/v4/user", &owner, "GET", None, 200);
    let pat = api(
        &base,
        &format!("/api/v4/users/{}/personal_access_tokens", user["id"]),
        &owner,
        "POST",
        Some(json!({"name":"module-test","scopes":["api"]})),
        201,
    );
    let mut bearer = tempfile::NamedTempFile::new().unwrap();
    writeln!(
        bearer,
        "Authorization: Bearer {}",
        pat["token"].as_str().unwrap()
    )
    .unwrap();
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"modules","visibility":"private"})),
        201,
    );
    let packages = format!("/api/v4/projects/{}/packages", project["id"]);
    let auth = format!("@{}", owner.path().display());
    let upload = |version: &str| {
        request(
            &base,
            &format!("{packages}/terraform/modules/demo/local/{version}/file"),
            &["-H", &auth, "-X", "PUT", "--data-binary", version],
        )
        .0
    };
    assert_eq!(upload("v1.0.0"), 400);
    for v in ["1.9.0", "1.10.0"] {
        assert_eq!(upload(v), 201);
        assert_eq!(upload(v), 403);
    }
    assert_eq!(api(&base, &packages, &owner, "GET", None, 200), json!([]));
    let rows = api(
        &base,
        &format!("{packages}?package_type=terraform_module"),
        &owner,
        "GET",
        None,
        200,
    );
    assert_eq!(rows.as_array().unwrap().len(), 2);
    let project_path = format!("{packages}/terraform/modules/demo/local");
    assert_eq!(
        request(&base, &project_path, &["-H", &auth]),
        (200, "1.10.0".to_owned())
    );
    let registry = "/api/v4/packages/terraform/modules/v1/infra/demo/local";
    let versions = api(
        &base,
        &format!("{registry}/versions"),
        &bearer,
        "GET",
        None,
        200,
    );
    assert_eq!(versions["modules"][0]["versions"][0]["version"], "1.10.0");
    let (status, response) = request(
        &base,
        &format!("{registry}/1.10.0/download"),
        &["-i", "-H", &format!("@{}", bearer.path().display())],
    );
    assert_eq!(status, 204);
    let url = response
        .lines()
        .find_map(|line| {
            line.split_once(": ")
                .filter(|(k, _)| k.eq_ignore_ascii_case("x-terraform-get"))
                .map(|(_, v)| v)
        })
        .unwrap();
    assert!(!url.contains(pat["token"].as_str().unwrap()));
    assert_eq!(request(&base, url, &[]).1, "1.10.0");
    assert_eq!(
        request(&base, &url.replace("1.10.0/file", "1.9.0/file"), &[]).0,
        401
    );
    api(
        &base,
        &format!("/api/v4/personal_access_tokens/{}", pat["id"]),
        &owner,
        "DELETE",
        None,
        204,
    );
    assert_eq!(request(&base, url, &[]).0, 401);
}

#[test]
#[ignore = "uses a disposable PostgreSQL cluster, git and curl"]
fn composer_publishes_an_immutable_git_ref_and_hides_it_after_deletion() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "phpmaintainer");
    let stranger = auth_for(&db, "unrelated");
    let (_app, base) = serve(db.forge(), root.path());
    let group = api(
        &base,
        "/api/v4/groups",
        &owner,
        "POST",
        Some(json!({"name":"libraries","path":"libraries","visibility":"private"})),
        201,
    );
    let create = |name: &str| {
        let project = api(
            &base,
            "/api/v4/projects",
            &owner,
            "POST",
            Some(
                json!({"name":name,"namespace_id":group["id"],"visibility":"private","initialize_with_readme":true}),
            ),
            201,
        );
        let prefix = format!("/api/v4/projects/{}", project["id"]);
        api(
            &base,
            &format!("{prefix}/repository/files/composer.json"),
            &owner,
            "POST",
            Some(
                json!({"branch":"main","commit_message":"add library","content":r#"{"name":"vendor/lib","license":"MIT"}"#}),
            ),
            201,
        );
        format!("{prefix}/packages")
    };
    let packages = create("example");
    let other = create("second");
    let publish = |path: &str| {
        request(
            &base,
            &format!("{path}/composer"),
            &[
                "-H",
                &format!("@{}", owner.path().display()),
                "--data",
                "branch=main",
            ],
        )
        .0
    };
    assert_eq!(publish(&packages), 201);
    assert_eq!(publish(&other), 400);
    let index = format!(
        "/api/v4/group/{}/-/packages/composer/p2/vendor/lib.json",
        group["id"]
    );
    let meta = api(&base, &index, &owner, "GET", None, 200);
    let dist = &meta["packages"]["vendor/lib"]["dev-main"]["dist"];
    let url = dist["url"].as_str().unwrap().strip_prefix(&base).unwrap();
    assert!(url.ends_with(dist["reference"].as_str().unwrap()));
    let dest = root.path().join("archive.zip");
    let fetch = |cred: &tempfile::NamedTempFile| {
        request(
            &base,
            url,
            &[
                "-H",
                &format!("@{}", cred.path().display()),
                "-o",
                dest.to_str().unwrap(),
            ],
        )
        .0
    };
    assert_eq!(fetch(&owner), 200);
    let zip = zip::ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
    assert!(
        zip.file_names()
            .any(|name| name.unwrap().ends_with("/composer.json"))
    );
    assert_eq!(fetch(&stranger), 404);
    let rows = api(
        &base,
        &format!(
            "/api/v4/groups/{}/packages?package_type=composer",
            group["id"]
        ),
        &owner,
        "GET",
        None,
        200,
    );
    assert_eq!(rows.as_array().unwrap().len(), 1);
    let path = format!("{packages}/{}", rows[0]["id"]);
    assert_eq!(
        api(
            &base,
            &format!("{path}/package_files"),
            &owner,
            "GET",
            None,
            200
        ),
        json!([])
    );
    api(&base, &path, &owner, "DELETE", None, 204);
    assert_eq!(fetch(&owner), 404);
    assert_eq!(publish(&other), 201);
}
