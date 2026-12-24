use super::{Api, GitAccount, Postgres, serve};
use serde_json::{Value, json};

const GATE: &str = "gate:\n  script: echo example\n  when: manual\n  allow_failure: false\n";

fn project(config: &str, check: impl FnOnce(Api<'_>, Api<'_>, &str)) {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let (_app, base) = serve(db.forge(), root.path());
    let owner = GitAccount::create(&db, root.path(), &base, "owner");
    let member = GitAccount::create(&db, root.path(), &base, "member");
    let owner = Api::new(&base, &owner);
    let member = Api::new(&base, &member);
    let project = owner.post(
        "/api/v4/projects",
        json!({"name":"gate","initialize_with_readme":true}),
    );
    let path = format!("/api/v4/projects/{}", project["id"]);
    owner.post(
        &format!("{path}/members"),
        json!({"user_id":member.get("/api/v4/user")["id"],"access_level":20}),
    );
    if !config.is_empty() {
        commit_config(owner, &path, config);
    }
    check(owner, member, &path);
}

fn commit_config(owner: Api<'_>, project: &str, config: &str) -> Value {
    owner.post(
        &format!("{project}/repository/commits"),
        json!({"branch":"main","commit_message":"Add CI gate","actions":[
        {"action":"create","file_path":".gitlab-ci.yml","content":config}]}),
    )
}

fn pipeline(owner: Api<'_>, project: &str) -> String {
    let row = owner.post(&format!("{project}/pipeline"), json!({"ref":"main"}));
    format!("{project}/pipelines/{}", row["id"])
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn deleting_a_pipeline_removes_attempts_and_filtered_results() {
    project(GATE, |owner, reader, p| {
        let url = pipeline(owner, p);
        let jobs = format!("{url}/jobs");
        let job = format!("{p}/jobs/{}", owner.get(&jobs)[0]["id"]);
        owner.expect("POST", &format!("{url}/cancel"), Some(json!({})), 200);
        owner.post(&format!("{url}/retry"), json!({}));
        let list = format!("{p}/pipelines?source=api&ref=main&per_page=5");
        reader.expect("DELETE", &url, None, 403);
        assert_eq!(owner.get(&list)[0]["id"], owner.get(&url)["id"]);
        owner.expect("DELETE", &url, None, 204);
        owner.expect("DELETE", &url, None, 404);
        for path in [&url, &jobs, &job] {
            owner.expect("GET", path, None, 404);
        }
        assert_eq!(owner.get(&list), json!([]));
    });
}
