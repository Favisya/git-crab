use super::{
    Postgres, checked,
    deploy_keys::{api, auth_for},
    serve, wait_for,
};
use serde_json::json;
use std::process::Command;

#[test]
#[ignore = "requires local PostgreSQL, Git and curl"]
fn purge_preserves_reclaimed_routes_and_rechecks_ownership_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Postgres::start(root);
    let owner = auth_for(&db, "owner");
    let developer = auth_for(&db, "developer");
    let sql = |query: &str| {
        String::from_utf8(checked(Command::new("psql").args([
            "-XAtq",
            "-v",
            "ON_ERROR_STOP=1",
            "-d",
            db.dsn.as_str(),
            "-c",
            query,
        ])))
        .unwrap()
        .trim()
        .to_owned()
    };
    let (app, base) = serve(db.forge(), root);
    let create = |name: &str| {
        let project = api(
            &base,
            "/api/v4/projects",
            &owner,
            "POST",
            Some(json!({"name":name,"initialize_with_readme":true})),
            201,
        );
        format!("/api/v4/projects/{}", project["id"])
    };
    let path = create("original");
    api(&base, "/owner/original/edit", &developer, "GET", None, 404);
    let header = format!("@{}", owner.path().display());
    let (status, page) = super::request(&base, "/owner/original/edit", &["-H", &header]);
    assert_eq!(status, 200);
    assert!(page.contains(r#"data-page="projects:edit""#));
    assert!(page.contains(r#"id="js-project-general-settings""#));
    let repo = sql("SELECT id FROM projects WHERE name='original'");
    let storage = root.join("repos").join(format!("{repo}.git"));
    api(
        &base,
        &format!("{path}/snippets"),
        &owner,
        "POST",
        Some(json!({
            "title":"example", "visibility":"private",
            "files":[{"file_path":"demo.txt","content":"project snippet"}]
        })),
        201,
    );
    let snippet = sql("SELECT repo_id FROM snippets WHERE project_id IS NOT NULL");
    let snippet_storage = root.join("repos").join(format!("{snippet}.git"));
    let delete = |url: &str, body, status| api(&base, url, &owner, "DELETE", body, status);
    api(
        &base,
        &format!("{path}/issues"),
        &owner,
        "POST",
        Some(json!({"title":"kept across restore"})),
        201,
    );
    delete(
        &format!("{path}?permanently_remove=true&full_path=owner/original"),
        None,
        400,
    );
    api(&base, &format!("{path}/archive"), &owner, "POST", None, 201);
    api(&base, &format!("{path}/archive"), &owner, "POST", None, 400);
    api(
        &base,
        &format!("{path}/unarchive"),
        &owner,
        "POST",
        None,
        201,
    );
    delete(&path, None, 202);
    let replacement = create("original");
    let restored = api(&base, &format!("{path}/restore"), &owner, "POST", None, 201);
    assert!(restored["path"].as_str().unwrap().starts_with("original-"));
    api(&base, &format!("{path}/issues/1"), &owner, "GET", None, 200);
    delete(&path, None, 202);
    let current = api(&base, &path, &owner, "GET", None, 200);
    delete(&format!("{path}?permanently_remove=true"), None, 400);
    delete(
        &path,
        Some(json!({"permanently_remove":true,"full_path":"owner/original"})),
        400,
    );
    let confirmation =
        json!({"permanently_remove":true,"full_path":current["path_with_namespace"]});
    api(
        &base,
        &path,
        &developer,
        "DELETE",
        Some(confirmation.clone()),
        404,
    );
    assert!(storage.is_dir());
    assert!(snippet_storage.is_dir());
    delete(&path, Some(confirmation), 202);
    wait_for(18, "project storage cleanup", || {
        (!storage.exists() && !snippet_storage.exists()).then_some(())
    });
    api(&base, &path, &owner, "GET", None, 404);
    assert_eq!(
        api(&base, &replacement, &owner, "GET", None, 200)["path"],
        "original"
    );
    let expired = create("expired");
    let revoked = create("revoked");
    let recent = create("recent");
    for path in [&expired, &revoked, &recent] {
        delete(path, None, 202);
    }
    drop(app);
    sql("UPDATE projects SET deletion_marked_at=now()-interval '31 days',
        deletion_marked_by=CASE WHEN original_slug='revoked' THEN 'developer' ELSE deletion_marked_by END
        WHERE original_slug IN ('expired','revoked')");
    let (_app, base) = serve(db.forge(), root);
    wait_for(18, "expired retention and loss of deletion rights", || {
        (sql("SELECT count(*) FROM projects WHERE original_slug IN ('expired','revoked')") == "0")
            .then_some(())
    });
    api(&base, &expired, &owner, "GET", None, 404);
    let kept = api(&base, &revoked, &owner, "GET", None, 200);
    assert_eq!(kept["path"], "revoked");
    assert!(kept["marked_for_deletion_on"].is_null());
    assert!(api(&base, &recent, &owner, "GET", None, 200)["marked_for_deletion_on"].is_string());
    api(&base, &replacement, &owner, "GET", None, 200);
}
