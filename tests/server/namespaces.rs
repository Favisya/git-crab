use super::{
    Postgres,
    deploy_keys::{api, auth_for},
    request_with_headers, serve,
};
use serde_json::{Value, json};
use tempfile::NamedTempFile;

fn group(base: &str, owner: &NamedTempFile, path: &str, parent: Option<i64>) -> i64 {
    let mut body = json!({"name":path,"path":path,"visibility":"private"});
    if let Some(id) = parent {
        body["parent_id"] = json!(id);
    }
    api(base, "/api/v4/groups", owner, "POST", Some(body), 201)["id"]
        .as_i64()
        .unwrap()
}

fn fixture(check: impl FnOnce(&str, &NamedTempFile, i64, i64)) {
    let dir = tempfile::tempdir().unwrap();
    let pg = Postgres::start(dir.path());
    let owner = auth_for(&pg, "owner");
    let (_app, base) = serve(pg.forge(), dir.path());
    let parent = group(&base, &owner, "scopedqa123", None);
    let child = group(&base, &owner, "crab-child", Some(parent));
    check(&base, &owner, parent, child);
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn ancestor_search_is_opt_in_for_both_results_and_totals() {
    fixture(|base, owner, parent, child| {
        let search = |query: &str, flags: &str, expected: &[i64]| {
            let path = format!("/api/v4/namespaces?search={query}{flags}");
            let header = NamedTempFile::new().unwrap();
            let (status, headers, body) = request_with_headers(
                base,
                &path,
                &["-H", &format!("@{}", owner.path().display())],
                header.path(),
            );
            assert_eq!(status, 200);
            let rows: Vec<Value> = serde_json::from_str(&body).unwrap();
            let ids: Vec<_> = rows.iter().map(|n| n["id"].as_i64().unwrap()).collect();
            assert_eq!(ids, expected);
            assert!(
                headers
                    .to_ascii_lowercase()
                    .lines()
                    .any(|line| line == format!("x-total: {}", expected.len()))
            );
        };
        for flags in ["", "&full_path_search=false"] {
            search("scopedqa123%2Fcrab-child", flags, &[]);
            search("scopedqa123", flags, &[parent]);
            search("crab-child", flags, &[child]);
        }
        search(
            "scopedqa123%2Fcrab-child",
            "&full_path_search=true",
            &[child],
        );
        search("scopedqa123", "&full_path_search=true", &[parent, child]);
    })
}
