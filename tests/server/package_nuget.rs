use super::{
    Postgres, checked,
    deploy_keys::{api, auth_for},
    request, serve,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::json;
use std::{
    fs,
    io::{Cursor, Write},
};
use tempfile::NamedTempFile;
use zip::{ZipWriter, write::SimpleFileOptions};

fn package(version: &str, symbols: bool) -> NamedTempFile {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("Local.Sample.nuspec", SimpleFileOptions::default())
        .unwrap();
    write!(zip,r#"<?xml version="1.0" encoding="utf-8"?>
        <package xmlns="http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd">
          <metadata>
            <id>Local.Sample</id><version>{version}</version>
            <authors>Fixture</authors><description>A &amp; B</description><tags>test check</tags>
            <dependencies>
              <group targetFramework="net8.0"><dependency id="Local.Lib" version="[2.0,3.0)" /></group>
              <group targetFramework="net9.0" />
            </dependencies>
          </metadata>
        </package>"#).unwrap();
    let path = if symbols {
        "lib/net8.0/sample.pdb"
    } else {
        "lib/net8.0/sample.dll"
    };
    zip.start_file(path, SimpleFileOptions::default()).unwrap();
    zip.write_all(b"synthetic").unwrap();
    let mut file = NamedTempFile::new().unwrap();
    file.write_all(&zip.finish().unwrap().into_inner()).unwrap();
    file
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn project_nuget_source_preserves_metadata_archives_and_revokes_credentials() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "owner");
    let other = auth_for(&db, "outsider");
    checked(db.forge().args(["grant-instance-admin", "owner"]));
    let (_app, base) = serve(db.forge(), root.path());
    let user = api(&base, "/api/v4/user", &owner, "GET", None, 200);
    let pat = api(
        &base,
        &format!("/api/v4/users/{}/personal_access_tokens", user["id"]),
        &owner,
        "POST",
        Some(json!({"name":"nuget-test","scopes":["api"]})),
        201,
    );
    let token = pat["token"].as_str().unwrap();
    let mut key = NamedTempFile::new().unwrap();
    writeln!(key, "X-NuGet-ApiKey: {token}").unwrap();
    let mut basic = NamedTempFile::new().unwrap();
    writeln!(
        basic,
        "Authorization: Basic {}",
        STANDARD.encode(format!("owner:{token}"))
    )
    .unwrap();
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"source","visibility":"private"})),
        201,
    );
    let catalog = format!("/api/v4/projects/{}/packages", project["id"]);
    let source = format!("{catalog}/nuget");
    let path = |suffix: &str| format!("{source}/{suffix}");
    let (status, index) = request(&base, &path("index.json"), &[]);
    assert_eq!(status, 200);
    let index: serde_json::Value = serde_json::from_str(&index).unwrap();
    let resources = index["resources"].as_array().unwrap();
    assert_eq!(resources.len(), 9);
    assert!(
        resources
            .iter()
            .any(|r| r["@type"] == "PackagePublish/2.0.0" && r["@id"] == format!("{base}{source}"))
    );
    let (code, challenge) = request(&base, &path("query"), &["-i"]);
    assert_eq!(code, 401);
    assert!(challenge.contains("Basic realm=\"GitLab Packages Registry\""));
    let upload = |target: &str, auth: &NamedTempFile, file: &NamedTempFile| {
        let file = format!(
            "package=@{};type=application/octet-stream",
            file.path().display()
        );
        request(
            &base,
            &path(target),
            &[
                "-H",
                &format!("@{}", auth.path().display()),
                "-X",
                "PUT",
                "-F",
                &file,
            ],
        )
        .0
    };
    let package_file = package("1.2", false);
    let symbols = package("1.2", true);
    assert_eq!(upload("", &key, &NamedTempFile::new().unwrap()), 400);
    assert_eq!(upload("symbolpackage/", &key, &symbols), 400);
    assert_eq!(upload("", &key, &package_file), 201);
    assert_eq!(upload("v2/", &basic, &package_file), 201);
    assert_eq!(upload("symbolpackage/", &basic, &symbols), 201);
    assert_eq!(upload("", &key, &package("1.10.0-beta.1", false)), 201);
    let get = |url: &str| api(&base, &path(url), &basic, "GET", None, 200);
    for (resource, expected) in [
        ("v2", "service"),
        ("v2/$metadata", "Edmx"),
        ("v2/FindPackagesById()?id=%27Local.Sample%27", "entry"),
        (
            "v2/Packages()?$filter=tolower(Id)%20eq%20%27local.sample%27",
            "entry",
        ),
        ("v2/Packages(Id='Local.Sample',Version='1.2')", "entry"),
    ] {
        let (status, body) = request(&base, &path(resource), &[]);
        assert_eq!(status, 200, "{resource}");
        let xml = roxmltree::Document::parse(&body).unwrap();
        assert!(xml.root_element().has_tag_name(expected));
        if resource.contains("Version=") {
            let content = xml
                .descendants()
                .find(|n| n.has_tag_name("content"))
                .unwrap();
            let url = content.attribute("src").unwrap();
            assert_eq!(
                url,
                format!("{base}{source}/download/Local.Sample/1.2/Local.Sample.1.2.nupkg")
            );
            assert_eq!(request(&base, url.strip_prefix(&base).unwrap(), &[]).0, 401);
        }
    }
    assert_eq!(
        request(&base, &path("v2/FindPackagesById()?id=%27a%3Cb%27"), &[]).0,
        400
    );
    let via_key = api(
        &base,
        &path("query?q=sample&prerelease=False"),
        &key,
        "GET",
        None,
        200,
    );
    let search = get("query?q=sample&prerelease=false");
    assert_eq!(search["totalHits"], 1);
    assert_eq!(search, via_key);
    assert_eq!(search["data"][0]["id"], "Local.Sample");
    assert_eq!(search["data"][0]["version"], "1.2");
    assert_eq!(get("query?take=1&skip=1")["data"], json!([]));
    let page = get("metadata/local.sample/index.json");
    assert_eq!(page["items"][0]["count"], 2);
    assert_eq!(page["items"][0]["upper"], "1.10.0-beta.1");
    let details = get("metadata/local.sample/1.2.0.json");
    let entry = &details["catalogEntry"];
    assert_eq!(entry["description"], "A & B");
    assert_eq!(entry["dependencyGroups"][0]["targetFramework"], "net8.0");
    assert_eq!(
        entry["dependencyGroups"][0]["dependencies"][0]["range"],
        "[2.0,3.0)"
    );
    assert!(entry["dependencyGroups"][1].get("dependencies").is_none());
    let versions = "download/local.sample/index.json";
    assert_eq!(get(versions)["versions"], json!(["1.10.0-beta.1", "1.2"]));
    for (ext, input) in [("nupkg", &package_file), ("snupkg", &symbols)] {
        let file = path(&format!(
            "download/local.sample/1.2.0/local.sample.1.2.0.{ext}"
        ));
        let dest = root.path().join(ext);
        let status = request(
            &base,
            &file,
            &[
                "-H",
                &format!("@{}", basic.path().display()),
                "-o",
                dest.to_str().unwrap(),
            ],
        )
        .0;
        assert_eq!(status, 200);
        assert!(fs::read(dest).unwrap() == fs::read(input.path()).unwrap());
        api(&base, &file, &other, "GET", None, 404);
    }
    api(
        &base,
        &format!("/api/v4/personal_access_tokens/{}", pat["id"]),
        &owner,
        "DELETE",
        None,
        204,
    );
    api(&base, &path(versions), &basic, "GET", None, 401);
    assert_eq!(upload("", &key, &package_file), 401);
    api(
        &base,
        &path("Local.Sample/1.2.0"),
        &key,
        "DELETE",
        None,
        401,
    );
    api(
        &base,
        &path("Local.Sample/1.2.0"),
        &owner,
        "DELETE",
        None,
        204,
    );
    api(
        &base,
        &path("metadata/local.sample/1.2.json"),
        &owner,
        "GET",
        None,
        404,
    );
    let remaining = api(
        &base,
        &format!("{catalog}?package_type=nuget"),
        &owner,
        "GET",
        None,
        200,
    );
    assert_eq!(remaining.as_array().unwrap().len(), 1);
    assert_eq!(remaining[0]["version"], "1.10.0-beta.1");
}
