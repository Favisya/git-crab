use super::{
    Postgres,
    deploy_keys::{api, auth_for},
    serve,
};
use serde_json::{Value, json};
use tempfile::NamedTempFile;

fn fixture(check: impl FnOnce(&str, &str, &str, &NamedTempFile, &NamedTempFile)) {
    let dir = tempfile::tempdir().unwrap();
    let db = Postgres::start(dir.path());
    let owner = auth_for(&db, "owner");
    let other = auth_for(&db, "outsider");
    let (_app, base) = serve(db.forge(), dir.path());
    let post = |path: &str, data| api(&base, path, &owner, "POST", Some(data), 201);
    let project = post(
        "/api/v4/projects",
        json!({
            "name":"history", "visibility":"private","default_branch":"main","initialize_with_readme":true
        }),
    );
    let scope = format!("/api/v4/projects/{}", project["id"]);
    let change = post(
        &format!("{scope}/repository/commits"),
        json!({
            "branch":"feature", "start_branch":"main","commit_message":"Add guide",
            "actions":[{"action":"create","file_path":"docs/qa scenario.txt","content":"one\n"}]
        }),
    );
    check(
        &base,
        &scope,
        change["id"].as_str().unwrap(),
        &owner,
        &other,
    );
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn commit_discussions_include_flat_comments_and_keep_replies_together() {
    fixture(|base, scope, sha, owner, other| {
        let commit = format!("{scope}/repository/commits/{sha}");
        let url = format!("{commit}/discussions");
        let post = |path: &str, data: Value| api(base, path, owner, "POST", Some(data), 201);
        let get = |path: &str| api(base, path, owner, "GET", None, 200);
        post(
            &format!("{commit}/comments"),
            json!({"note":"Fixture note"}),
        );
        assert_eq!(
            get(&format!("{commit}/comments"))[0]["note"],
            "Fixture note"
        );
        let thread = post(&url, json!({"body":"Fixture discussion"}));
        let id = thread["id"].as_str().unwrap();
        let path = format!("{url}/{id}");
        assert_eq!(thread["individual_note"], false);
        assert_eq!(thread["notes"][0]["body"], "Fixture discussion");
        assert_eq!(thread["notes"][0]["noteable_type"], "Commit");
        assert_eq!(thread["notes"][0]["commit_id"], sha);
        assert_eq!(get(&path), thread);
        let list = get(&url);
        assert_eq!(list.as_array().unwrap().len(), 2);
        assert_eq!(list[0]["individual_note"], true);
        assert_eq!(list[0]["notes"][0]["body"], "Fixture note");
        assert_eq!(list[1], thread);
        api(base, &path, other, "GET", None, 404);
        let unrelated = format!("{scope}/repository/commits/main/discussions/{id}");
        api(base, &unrelated, owner, "GET", None, 404);
        api(
            base,
            &format!("{unrelated}/notes"),
            owner,
            "POST",
            Some(json!({"body":"wrong commit"})),
            404,
        );
        let reply = post(&format!("{path}/notes"), json!({"body":"reply"}));
        let note = format!("{path}/notes/{}", reply["id"]);
        let edited = api(
            base,
            &note,
            owner,
            "PUT",
            Some(json!({"body":"updated"})),
            200,
        );
        assert_eq!(edited["body"], "updated");
        let updated = get(&path);
        assert_eq!(updated["notes"].as_array().unwrap().len(), 2);
        assert_eq!(updated["notes"][1], edited);
        assert_eq!(get(&format!("{url}?per_page=1&page=2")), json!([updated]));
    });
}
