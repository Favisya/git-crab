use super::{
    Postgres, checked,
    deploy_keys::{api, auth_for},
    serve, wait_for,
};
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
#[ignore = "requires PostgreSQL, Git, curl and tar"]
fn export_resumes_after_restart_and_rechecks_access_before_download() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Postgres::start(root);
    let owner = auth_for(&db, "owner");
    let maintainer = auth_for(&db, "maintainer");
    let guest = auth_for(&db, "guest");
    let (server, base) = serve(db.forge(), root);
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"portable","visibility":"private"})),
        201,
    );
    let path = format!("/api/v4/projects/{}", project["id"]);
    let export = format!("{path}/export");
    let import = format!("{path}/import");
    api(&base, &import, &guest, "GET", None, 404);
    let state = api(&base, &import, &owner, "GET", None, 200);
    assert_eq!(state["import_status"], "none");
    assert_eq!(state["failed_relations"], json!([]));
    assert_eq!(state["path_with_namespace"], "owner/portable");
    let download = format!("{export}/download");
    api(&base, &export, &guest, "GET", None, 404);
    let add_member = |username: &str, level: u32| {
        api(
            &base,
            &format!("{path}/members"),
            &owner,
            "POST",
            Some(json!({"username":username,"access_level":level})),
            201,
        )
    };
    add_member("guest", 10);
    api(&base, &export, &guest, "POST", None, 403);
    let member = add_member("maintainer", 40);
    let status = |base: &str| api(base, &export, &maintainer, "GET", None, 200);
    assert_eq!(status(&base)["export_status"], "none");
    api(
        &base,
        &export,
        &maintainer,
        "POST",
        Some(json!({"excluded_relations":["repository"]})),
        400,
    );
    api(
        &base,
        &export,
        &maintainer,
        "POST",
        Some(json!({"description":"Transport","excluded_relations":["issues"]})),
        202,
    );
    let finish = |base: &str| {
        wait_for(30, "completed export", || {
            let state = status(base);
            assert_ne!(state["export_status"], "failed");
            (state["export_status"] == "finished").then_some(state)
        })
    };
    let state = finish(&base);
    assert!(
        state["_links"]["api_url"]
            .as_str()
            .unwrap()
            .ends_with(&download)
    );
    assert!(
        state["_links"]["web_url"]
            .as_str()
            .unwrap()
            .ends_with("/owner/portable/download_export")
    );
    assert_eq!(
        api(&base, &export, &owner, "GET", None, 200)["export_status"],
        "none"
    );
    api(&base, &download, &owner, "GET", None, 404);
    drop(server);
    let sql = |statement: &str| {
        checked(Command::new("psql").args([
            "-XAtq",
            "-v",
            "ON_ERROR_STOP=1",
            db.dsn.as_str(),
            "-c",
            statement,
        ]))
    };
    sql("UPDATE project_exports SET state='started',archive=NULL,completed_at=NULL");
    let (_server, base) = serve(db.forge(), root);
    finish(&base);
    let data = checked(Command::new("curl").args([
        "--fail",
        "--noproxy",
        "*",
        "-sS",
        "-H",
        &format!("@{}", maintainer.path().display()),
        &format!("{base}{download}"),
    ]));
    let file = root.join("export.tar.gz");
    fs::write(&file, data).unwrap();
    let metadata = checked(
        Command::new("tar")
            .arg("-xOzf")
            .arg(&file)
            .arg("tree/project.json"),
    );
    let metadata: Value = serde_json::from_slice(&metadata).unwrap();
    assert_eq!(metadata["description"], "Transport");
    api(&base, &download, &maintainer, "GET", None, 429);
    sql("DELETE FROM project_export_requests");
    api(
        &base,
        &format!("{path}/members/{}", member["id"]),
        &owner,
        "DELETE",
        None,
        204,
    );
    api(&base, &download, &maintainer, "GET", None, 404);
    api(
        &base,
        "/owner/portable/download_export",
        &maintainer,
        "GET",
        None,
        404,
    );
}
