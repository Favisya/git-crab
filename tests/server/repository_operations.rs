use super::{
    Postgres,
    deploy_keys::{api, auth_for},
    serve,
};
use serde_json::{Value, json};
use tempfile::NamedTempFile;

struct Project<'a> {
    base: &'a str,
    scope: String,
    owner: &'a NamedTempFile,
    other: &'a NamedTempFile,
}

impl Project<'_> {
    fn call(&self, path: &str, method: &str, data: Option<Value>, status: u16) -> Value {
        api(
            self.base,
            &format!("{}{path}", self.scope),
            self.owner,
            method,
            data,
            status,
        )
    }
    fn get(&self, path: &str) -> Value {
        self.call(path, "GET", None, 200)
    }
    fn create(&self, path: &str, data: Value) -> Value {
        self.call(path, "POST", Some(data), 201)
    }
    fn change(&self, branch: &str, start: Option<&str>, message: &str, action: Value) -> String {
        let mut data = json!({"branch":branch,"commit_message":message,"actions":[action]});
        if let Some(start) = start {
            data["start_branch"] = json!(start);
        }
        self.create("/repository/commits", data)["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

fn fixture(check: impl FnOnce(&Project<'_>, &str)) {
    let dir = tempfile::tempdir().unwrap();
    let db = Postgres::start(dir.path());
    let owner = auth_for(&db, "owner");
    let other = auth_for(&db, "outsider");
    let (_app, base) = serve(db.forge(), dir.path());
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"repository-ops","visibility":"private","default_branch":"main"})),
        201,
    );
    let p = Project {
        base: &base,
        scope: format!("/api/v4/projects/{}", project["id"]),
        owner: &owner,
        other: &other,
    };
    let first = p.change(
        "main",
        None,
        "Add guide",
        json!({"action":"create","file_path":"docs/qa scenario.txt","content":"one\n"}),
    );
    check(&p, &first);
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn languages_use_default_branch_and_exclude_plain_text() {
    fixture(|p, _| {
        assert_eq!(p.get("/languages"), json!({}));
        api(
            p.base,
            &format!("{}/languages", p.scope),
            p.other,
            "GET",
            None,
            404,
        );
        let source =
            json!({"action":"create","file_path":"src/lib.rs","content":"pub fn main() {}\n"});
        p.change("topic", Some("main"), "Add Rust", source.clone());
        assert_eq!(p.get("/languages"), json!({}));
        p.change("main", None, "Add Rust", source);
        assert_eq!(p.get("/languages"), json!({"Rust":100.0}));
    })
}

fn feature(p: &Project<'_>) -> String {
    p.change(
        "feature",
        Some("main"),
        "Update guide\n\nChangelog: added",
        json!({"action":"update","file_path":"docs/qa scenario.txt","content":"one\ntwo\n"}),
    )
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn changelog_preview_matches_committed_range() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    fixture(|p, a| {
        let b = feature(p);
        let path = "/repository/changelog";
        let preview = p.get(&format!(
            "{path}?version=1.0.0&from={a}&to={b}&date=2024-01-01T10:00:00Z"
        ));
        let notes = preview["notes"].as_str().unwrap();
        assert!(
            notes.starts_with("## 1.0.0 (2024-01-01)\n\n### added (1 change)\n\n- [Update guide](")
        );
        assert!(notes.ends_with(&format!("/-/commit/{b})\n")));
        let body = json!({"branch":"feature","from":a,"to":b,"version":"1.0.0","date":"2024-01-01T10:00:00Z"});
        api(
            p.base,
            &format!("{}{path}", p.scope),
            p.other,
            "POST",
            Some(body.clone()),
            404,
        );
        p.call(path, "POST", Some(body), 200);
        let file = p.get("/repository/files/CHANGELOG.md?ref=feature");
        assert_eq!(
            STANDARD.decode(file["content"].as_str().unwrap()).unwrap(),
            notes.as_bytes()
        );
        assert_eq!(p.get("/repository/branches/main")["commit"]["id"], a);
    })
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn cherry_pick_preview_checks_the_actual_merge_without_moving_the_target() {
    fixture(|p, a| {
        let b = feature(p);
        p.create(
            "/repository/branches",
            json!({"branch":"copy","ref":"main"}),
        );
        let path = format!("/repository/commits/{b}/cherry_pick");
        let body = json!({"branch":"copy","dry_run":true});
        api(
            p.base,
            &format!("{}{path}", p.scope),
            p.other,
            "POST",
            Some(body.clone()),
            404,
        );
        assert_eq!(
            p.call(&path, "POST", Some(body), 200),
            json!({"dry_run":"success"})
        );
        assert_eq!(p.get("/repository/branches/copy")["commit"]["id"], a);
        p.call(
            &path,
            "POST",
            Some(json!({"branch":"feature","dry_run":true})),
            400,
        );
        let c = p.change(
            "copy",
            None,
            "Diverge",
            json!({"action":"update","file_path":"docs/qa scenario.txt","content":"three\n"}),
        );
        p.call(
            &path,
            "POST",
            Some(json!({"branch":"copy","dry_run":true})),
            400,
        );
        assert_eq!(p.get("/repository/branches/copy")["commit"]["id"], c);
    })
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn revert_preview_applies_the_inverse_change_only_in_staging() {
    fixture(|p, _| {
        let b = feature(p);
        let path = format!("/repository/commits/{b}/revert");
        let body = json!({"branch":"feature","dry_run":true});
        assert_eq!(
            p.call(&path, "POST", Some(body), 200),
            json!({"dry_run":"success"})
        );
        assert_eq!(p.get("/repository/branches/feature")["commit"]["id"], b);
        p.call(
            &path,
            "POST",
            Some(json!({"branch":"main","dry_run":true})),
            400,
        );
        p.call(
            &path,
            "POST",
            Some(json!({"branch":"feature","dry_run":false})),
            400,
        );
        assert_eq!(p.get("/repository/branches/feature")["commit"]["id"], b);
    })
}
