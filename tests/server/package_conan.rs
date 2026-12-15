use super::{
    Postgres,
    deploy_keys::{api, auth_for},
    request, serve,
};
use serde_json::json;
use std::io::Write;

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn conan_revisions_are_isolated_and_tokens_follow_project_membership() {
    let dir = tempfile::tempdir().unwrap();
    let db = Postgres::start(dir.path());
    let owner = auth_for(&db, "conan-owner");
    let writer = auth_for(&db, "conan-writer");
    let (_app, base) = serve(db.forge(), dir.path());
    let create = |name: &str| {
        let project = api(
            &base,
            "/api/v4/projects",
            &owner,
            "POST",
            Some(json!({"name":name,"visibility":"private"})),
            201,
        );
        format!("/api/v4/projects/{}", project["id"])
    };
    let project = create("recipes");
    let other = create("second");
    let uid = api(&base, "/api/v4/user", &writer, "GET", None, 200)["id"].clone();
    for p in [&project, &other] {
        api(
            &base,
            &format!("{p}/members"),
            &owner,
            "POST",
            Some(json!({"user_id":uid,"access_level":30})),
            201,
        );
    }
    let root = format!("{project}/packages/conan");
    let get = |url: &str, auth: &tempfile::NamedTempFile| {
        request(&base, url, &["-H", &format!("@{}", auth.path().display())])
    };
    assert_eq!(
        request(&base, &format!("{root}/v1/ping"), &[]),
        (200, "\"revisions\"".into())
    );
    let (status, token) = get(&format!("{root}/v2/users/authenticate"), &writer);
    assert_eq!(status, 200);
    let mut bearer = tempfile::NamedTempFile::new().unwrap();
    writeln!(bearer, "Authorization: Bearer {token}").unwrap();
    assert_eq!(
        get(&format!("{root}/v2/users/check_credentials"), &bearer).0,
        200
    );
    assert_eq!(
        get(
            &format!("{other}/packages/conan/v2/users/check_credentials"),
            &bearer
        )
        .0,
        401
    );
    let recipe = "probe/1.2.3/ci/stable";
    let legacy = format!("{root}/v1/conans/{recipe}");
    assert_eq!(request(&base, &legacy, &[]).0, 404);
    assert_eq!(get(&legacy, &bearer), (200, "{}".into()));
    assert_eq!(get(&format!("{legacy}/digest"), &bearer).0, 404);
    assert_eq!(get(&format!("{legacy}/download_urls"), &bearer).0, 404);
    let target = api(
        &base,
        &format!("{legacy}/upload_urls"),
        &bearer,
        "POST",
        Some(json!({"conanfile.py":3})),
        200,
    );
    let file = target["conanfile.py"]
        .as_str()
        .unwrap()
        .strip_prefix(&base)
        .unwrap();
    let put = |url: &str, body: &str| {
        request(
            &base,
            url,
            &[
                "-H",
                &format!("@{}", bearer.path().display()),
                "-X",
                "PUT",
                "--data-binary",
                body,
            ],
        )
        .0
    };
    assert_eq!(put(file, "abc"), 200);
    let check = request(
        &base,
        file,
        &[
            "-H",
            &format!("@{}", bearer.path().display()),
            "-H",
            "X-Checksum-Deploy: true",
            "-X",
            "PUT",
        ],
    );
    assert_eq!(check.0, 404);
    assert_eq!(get(file, &bearer).1, "abc");
    assert_eq!(
        api(&base, &legacy, &bearer, "GET", None, 200)["conanfile.py"],
        "900150983cd24fb0d6963f7d28e17f72"
    );
    let optional = format!("{root}/v2/conans/scoped/1.2.3");
    let files = format!("revisions/{}/files/conanfile.py", "f".repeat(32));
    assert_eq!(put(&format!("{optional}/_/stable/{files}"), "denied"), 404);
    for suffix in ["_/_", "ci/_"] {
        let path = format!("{optional}/{suffix}");
        assert_eq!(put(&format!("{path}/{files}"), suffix), 200);
        let revisions = api(
            &base,
            &format!("{path}/revisions"),
            &bearer,
            "GET",
            None,
            200,
        );
        assert_eq!(revisions["reference"], format!("scoped/1.2.3@{suffix}"));
    }
    assert_eq!(get(&format!("{optional}/_/_/{files}"), &bearer).1, "_/_");
    let root = format!("{root}/v2/conans/{recipe}");
    let rev = "a".repeat(32);
    let revision = format!("{root}/revisions/{rev}");
    let manifest = format!("{revision}/files/conanmanifest.txt");
    let binary = format!(
        "{revision}/packages/{}/revisions/{}/files/conanmanifest.txt",
        "b".repeat(40),
        "c".repeat(32)
    );
    assert_eq!(put(&manifest, "recipe"), 200);
    assert_eq!(put(&binary, "binary"), 200);
    assert_eq!(put(&manifest, "without checksum"), 200);
    assert_eq!(get(&manifest, &bearer).1, "recipe");
    let with_checksum = |url: &str| {
        request(
            &base,
            url,
            &[
                "-H",
                &format!("@{}", bearer.path().display()),
                "-H",
                "X-Checksum-Sha1: a9993e364706816aba3e25717850c26c9cd0d89d",
                "-X",
                "PUT",
                "--data-binary",
                "abc",
            ],
        )
        .0
    };
    assert_eq!(with_checksum(&manifest), 400);
    assert_eq!(with_checksum(file), 200);
    assert_eq!(put(&format!("{revision}/files/no-file"), "invalid"), 400);
    assert_eq!(
        api(&base, &format!("{root}/latest"), &bearer, "GET", None, 200)["revision"],
        rev
    );
    assert_eq!(get(&manifest, &bearer).1, "recipe");
    assert_eq!(get(&binary, &bearer).1, "binary");
    assert_eq!(get(file, &bearer).1, "abc");
    api(
        &base,
        &format!("{project}/members/{uid}"),
        &owner,
        "DELETE",
        None,
        204,
    );
    assert_eq!(get(&binary, &bearer).0, 404);
    assert_eq!(put(&manifest, "changed"), 404);
    assert_eq!(get(&manifest, &owner).1, "recipe");
    assert_eq!(
        request(
            &base,
            &revision,
            &[
                "-X",
                "DELETE",
                "-H",
                &format!("@{}", owner.path().display())
            ]
        )
        .0,
        200
    );
    assert_eq!(get(&manifest, &owner).0, 404);
    assert_eq!(get(&binary, &owner).0, 404);
    assert_eq!(get(file, &owner).1, "abc");
}
