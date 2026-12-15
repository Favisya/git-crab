use super::{
    Postgres, checked,
    deploy_keys::{api, auth_for},
    request, serve,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, process::Command};

#[test]
#[ignore = "requires PostgreSQL, Git and curl"]
fn preserves_private_issue_resources_without_replaying_removed_links() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Postgres::start(root);
    let owner = auth_for(&db, "owner");
    let guest = auth_for(&db, "guest");
    let (_server, base) = serve(db.forge(), root);
    api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"portable","visibility":"private"})),
        201,
    );
    let project = "/api/v4/projects/owner%2Fportable";
    api(
        &base,
        &format!("{project}/members"),
        &owner,
        "POST",
        Some(json!({"username":"guest","access_level":10})),
        201,
    );

    let git = |args: &[&str]| {
        String::from_utf8(checked(
            Command::new("git")
                .current_dir(root)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .args([
                    "-c",
                    "user.name=Design Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                ])
                .args(args),
        ))
        .unwrap()
        .trim()
        .to_owned()
    };
    git(&["init", "--template=", "-b", "main"]);
    let file = "designs/issue-1/diagram.png";
    fs::create_dir_all(root.join("designs/issue-1")).unwrap();
    fs::create_dir(root.join("lfs-objects")).unwrap();
    let oid = format!("{:x}", Sha256::digest(b"pixel"));
    fs::write(
        root.join(file),
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 5\n"),
    )
    .unwrap();
    git(&["add", file]);
    git(&["commit", "-m", "Add design"]);
    git(&["bundle", "create", "project.design.bundle", "--all"]);
    let sha = git(&["rev-parse", "HEAD"]);
    fs::write(
        root.join("lfs-objects.json"),
        json!({(oid.clone()):[2]}).to_string(),
    )
    .unwrap();
    let image = root.join("lfs-objects").join(&oid);
    fs::write(&image, b"wrong").unwrap();
    fs::write(root.join("users.tsv"), "1\towner\n").unwrap();
    let time = "2026-01-02T03:04:05Z";
    let design = json!({"project_id":7,"iid":2,"filename":"diagram.png","relative_position":null});
    let source = root.join("issues.ndjson");
    let active = json!({
        "id":10,"iid":1,"project_id":7,"title":"Test","state":"opened","author_id":1,
        "confidential":true,"created_at":time,"updated_at":time,
        "zoom_meetings":[{"project_id":7,"issue_status":"added","url":"https://zoom.us/j/55512345678"}],
        "designs":[design],"design_versions":[{"sha":sha,"author_id":1,"created_at":time,
            "actions":[{"event":"creation","design":design}]}]
    });
    let removed = json!({
        "id":11,"iid":2,"project_id":7,"title":"Markdown","description":"![image](diagram.png)",
        "imported_from":"github","imported":true,
        "state":"opened","author_id":1,"confidential":false,"created_at":time,"updated_at":time,
        "zoom_meetings":[{"project_id":7,"issue_status":"removed","url":"https://zoom.us/j/55512345679"}]
    });
    let write = |row: &Value| fs::write(&source, format!("{row}\n{removed}\n")).unwrap();
    let load = || {
        let mut cmd = db.forge();
        cmd.args([
            "import-issues",
            "--owner",
            "owner",
            "--name",
            "portable",
            "--source-project",
            "7",
            "--include-confidential",
            "--design-archive",
        ])
        .arg(root)
        .arg("--users")
        .arg(root.join("users.tsv"))
        .arg("--source")
        .arg(&source);
        cmd
    };
    write(&active);
    assert!(!load().status().unwrap().success());
    fs::write(&image, b"pixel").unwrap();
    let mut invalid = active.clone();
    invalid["design_versions"][0]["actions"][0]["event"] = json!("deletion");
    write(&invalid);
    assert!(!load().status().unwrap().success());
    invalid = active.clone();
    invalid["zoom_meetings"][0]["project_id"] = json!(8);
    write(&invalid);
    assert!(!load().status().unwrap().success());
    let issue = format!("{project}/issues/1");
    api(&base, &issue, &owner, "GET", None, 404);
    write(&active);
    checked(&mut load());
    api(&base, &issue, &guest, "GET", None, 404);
    let legacy = api(&base, &issue, &owner, "GET", None, 200);
    assert_eq!(legacy["imported"], true);
    assert_eq!(legacy["imported_from"], "gitlab_project");

    // An enriched checkpoint can fill in missing provenance once, without changing the receipt hash.
    let mut native = active.clone();
    native["imported_from"] = json!(0);
    write(&native);
    checked(&mut load());
    native["imported_from"] = json!(4);
    write(&native);
    assert!(!load().status().unwrap().success());
    write(&active);
    checked(&mut load());
    for (iid, source) in [(1, "none"), (2, "github")] {
        let path = format!("{project}/issues/{iid}");
        let row = api(&base, &path, &owner, "GET", None, 200);
        assert_eq!(row["imported"], source != "none");
        assert_eq!(row["imported_from"], source);
    }
    let read = |actor, iid: &str| {
        let query = r#"query($iid:String!){namespace(fullPath:"owner/portable"){workItem(iid:$iid){imported features{
            linkedResources{linkedResources{nodes{url}}}
            designs{designCollection{designs{nodes{event filename image}} versions{nodes{sha author{username}}}}}
        }}}}"#;
        let reply = api(
            &base,
            "/api/graphql",
            actor,
            "POST",
            Some(json!({"query":query,"variables":{"iid":iid}})),
            200,
        );
        assert!(reply["errors"].is_null(), "{reply}");
        let item = &reply["data"]["namespace"]["workItem"];
        if !item.is_null() {
            assert_eq!(item["imported"], iid == "2");
        }
        item["features"].clone()
    };
    assert!(read(&guest, "1").is_null());
    let first = read(&owner, "1");
    let collection = &first["designs"]["designCollection"];
    assert_eq!(collection["versions"]["nodes"][0]["sha"], sha);
    assert_eq!(
        collection["versions"]["nodes"][0]["author"]["username"],
        "owner"
    );
    let entry = &collection["designs"]["nodes"][0];
    assert_eq!(entry["event"], "CREATION");
    let url = url::Url::parse(entry["image"].as_str().unwrap()).unwrap();
    for (actor, status) in [(&owner, 200), (&guest, 404)] {
        let (actual, body) = request(
            &base,
            url.path(),
            &["-H", &format!("@{}", actor.path().display())],
        );
        assert_eq!(actual, status);
        if actual == 200 {
            assert_eq!(body, "pixel");
        }
    }
    assert_eq!(
        first["linkedResources"]["linkedResources"]["nodes"][0]["url"],
        "https://zoom.us/j/55512345678"
    );
    let second = read(&owner, "2");
    assert_eq!(
        second["linkedResources"]["linkedResources"]["nodes"],
        json!([])
    );
    assert_eq!(
        second["designs"]["designCollection"]["designs"]["nodes"],
        json!([])
    );
    api(
        &base,
        &format!("{issue}/notes"),
        &owner,
        "POST",
        Some(json!({"body":"Remove\n/remove_zoom"})),
        201,
    );
    checked(&mut load());
    assert_eq!(
        read(&owner, "1")["linkedResources"]["linkedResources"]["nodes"],
        json!([])
    );
}
