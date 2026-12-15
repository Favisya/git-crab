use super::{
    Postgres, checked,
    deploy_keys::{api, auth_for},
    request, serve,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{env, fs, io::Write};
use tempfile::NamedTempFile;

const MEDIA: &str = "application/vnd.git-lfs+json";

struct User {
    api: NamedTempFile,
    git: NamedTempFile,
    id: Value,
}

impl User {
    fn new(base: &str, db: Option<&Postgres>, key: &str) -> Self {
        let token = match db {
            Some(pg) => String::from_utf8(checked(
                pg.forge().args(["create-user", &key.to_ascii_lowercase()]),
            ))
            .unwrap()
            .trim()
            .to_owned(),
            None => env::var(key).unwrap(),
        };
        assert!(!token.is_empty() && !token.contains(['\n', '\r']));
        let mut header = NamedTempFile::new().unwrap();
        writeln!(header, "PRIVATE-TOKEN: {token}").unwrap();
        let me = api(base, "/api/v4/user", &header, "GET", None, 200);
        let mut git = NamedTempFile::new().unwrap();
        let basic = STANDARD.encode(format!("{}:{token}", me["username"].as_str().unwrap()));
        writeln!(git, "Authorization: Basic {basic}").unwrap();
        Self {
            api: header,
            git,
            id: me["id"].clone(),
        }
    }

    fn git(&self, base: &str, path: &str, method: &str, body: &str, status: u16) -> String {
        let header = format!("@{}", self.git.path().display());
        let mut args = vec![
            "-H",
            &header,
            "-H",
            "Accept: application/vnd.git-lfs+json",
            "-X",
            method,
        ];
        let media = format!("Content-Type: {MEDIA}");
        if method == "POST" {
            args.extend(["-H", &media]);
        }
        if method == "PUT" {
            args.extend(["-H", "Content-Type: application/octet-stream"]);
        }
        if !body.is_empty() {
            args.extend(["--data-binary", body]);
        }
        let (actual, reply) = request(base, path, &args);
        assert_eq!(actual, status, "{method} {path}, actor {}", self.id);
        reply
    }
}

#[test]
#[ignore = "uses isolated PostgreSQL or a disposable CE with three dedicated users"]
fn lfs_setting_and_transfer_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let db;
    let _server;
    let (base, local) = match env::var("FORGE_TEST_CE_URL") {
        Ok(url) => (url, None),
        Err(env::VarError::NotPresent) => {
            db = Postgres::start(dir.path());
            let url;
            (_server, url) = serve(db.forge(), dir.path());
            (url, Some(&db))
        }
        Err(e) => panic!("{e}"),
    };
    let base = base.trim_end_matches('/');
    let owner = User::new(base, local, "QA_TOKEN");
    let reader = User::new(base, local, "QA_PEER_TOKEN");
    let other = User::new(base, local, "QA_OUTSIDER_TOKEN");
    let id = uuid::Uuid::new_v4().simple().to_string();
    let name = format!("lfs-{id}");
    let call = |method: &str, path: &str, body: Option<Value>, status: u16| {
        api(
            base,
            &format!("/api/v4{path}"),
            &owner.api,
            method,
            body,
            status,
        )
    };
    let get = |path: &str| call("GET", path, None, 200);
    let create = |path: &str, body: Value| call("POST", path, Some(body), 201);
    let toggle = |path: &str, enabled: bool| {
        let result = call("PUT", path, Some(json!({"lfs_enabled":enabled})), 200);
        assert_eq!(result["lfs_enabled"], enabled);
        assert_eq!(get(path)["lfs_enabled"], enabled);
    };
    let group = create(
        "/groups",
        json!({"name":name,"path":name,"visibility":"private","lfs_enabled":false}),
    );
    let group_path = format!("/groups/{}", group["id"]);
    assert_eq!(group["lfs_enabled"], false);
    let scoped =
        |path: &str| json!({"namespace_id":group["id"],"name":path,"visibility":"private"});
    let inherited = create("/projects", scoped("inherited"));
    let inherited_path = format!("/projects/{}", inherited["id"]);
    assert_eq!(inherited["lfs_enabled"], false);
    let mut forced = scoped("override");
    forced["lfs_enabled"] = true.into();
    let enabled = create("/projects", forced);
    assert_eq!(enabled["lfs_enabled"], true);
    let mut forced = scoped("disabled");
    forced["lfs_enabled"] = false.into();
    let disabled = create("/projects", forced);
    let disabled_path = format!("/projects/{}", disabled["id"]);
    // CE reads the immediate namespace. A subgroup has its own default.
    let subgroup = create(
        "/groups",
        json!({"name":"sub","path":"sub","parent_id":group["id"],"visibility":"private"}),
    );
    assert_eq!(subgroup["lfs_enabled"], true);
    let nested = create(
        "/projects",
        json!({"namespace_id":subgroup["id"],"name":"nested","visibility":"private"}),
    );
    assert_eq!(nested["lfs_enabled"], true);
    let list = get(&format!("{group_path}/projects"));
    for entry in [&inherited, &enabled, &disabled] {
        let detail = list
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == entry["id"])
            .unwrap();
        assert_eq!(detail["lfs_enabled"], entry["lfs_enabled"]);
    }
    let compact = get(&format!("{group_path}/projects?simple=true"));
    assert_eq!(compact.as_array().unwrap().len(), 3);
    assert!(
        compact
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("lfs_enabled").is_none())
    );
    toggle(&group_path, true);
    assert_eq!(get(&inherited_path)["lfs_enabled"], true);
    assert_eq!(get(&disabled_path)["lfs_enabled"], false);
    toggle(&group_path, false);
    assert_eq!(get(&inherited_path)["lfs_enabled"], false);
    let enabled_path = format!("/projects/{}", enabled["id"]);
    assert_eq!(get(&enabled_path)["lfs_enabled"], true);
    let batch_path = |project: &Value| {
        format!(
            "/{}.git/info/lfs/objects/batch",
            project["path_with_namespace"].as_str().unwrap()
        )
    };
    let payload = format!("LFS {id}");
    let oid = format!("{:x}", Sha256::digest(payload.as_bytes()));
    let body =
        |op: &str| json!({"operation":op,"objects":[{"oid":oid,"size":payload.len()}]}).to_string();
    owner.git(base, &batch_path(&inherited), "POST", &body("upload"), 404);
    owner.git(base, &batch_path(&enabled), "POST", &body("upload"), 200);
    owner.git(base, &batch_path(&nested), "POST", &body("upload"), 200);
    let project = create("/projects", json!({"name":name,"visibility":"private"}));
    assert_eq!(project["lfs_enabled"], true);
    let path = format!("/projects/{}", project["id"]);
    let listed = get(&format!("/projects?search={id}"));
    let detail = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == project["id"])
        .unwrap();
    assert_eq!(detail["lfs_enabled"], true);
    let batch = batch_path(&project);
    let members = format!("{path}/members");
    create(&members, json!({"user_id":reader.id,"access_level":20}));
    let reader_view = || {
        api(
            base,
            &format!("/api/v4{path}"),
            &reader.api,
            "GET",
            None,
            200,
        )
    };
    assert_eq!(reader_view()["lfs_enabled"], true);
    api(
        base,
        &format!("/api/v4{path}"),
        &reader.api,
        "PUT",
        Some(json!({"lfs_enabled":false})),
        403,
    );
    api(
        base,
        &format!("/api/v4{path}"),
        &other.api,
        "GET",
        None,
        404,
    );
    let action = |operation: &str| {
        let reply = owner.git(base, &batch, "POST", &body(operation), 200);
        let reply: Value = serde_json::from_str(&reply).unwrap();
        let url = reply["objects"][0]["actions"][operation]["href"]
            .as_str()
            .unwrap();
        url.strip_prefix(base).unwrap().to_owned()
    };
    let put = action("upload");
    owner.git(base, &put, "PUT", &payload, 200);
    let download = action("download");
    for who in [&owner, &reader] {
        who.git(base, &batch, "POST", &body("download"), 200);
        assert_eq!(who.git(base, &download, "GET", "", 200), payload);
    }
    reader.git(base, &batch, "POST", &body("upload"), 403);
    reader.git(base, &put, "PUT", &payload, 403);
    let denied = |user: &User| {
        for op in ["upload", "download"] {
            user.git(base, &batch, "POST", &body(op), 404);
        }
        user.git(base, &put, "PUT", &payload, 404);
        user.git(base, &download, "GET", "", 404);
    };
    denied(&other);
    toggle(&path, false);
    assert_eq!(reader_view()["lfs_enabled"], false);
    for who in [&owner, &reader, &other] {
        denied(who);
    }
    toggle(&path, true);
    assert_eq!(reader.git(base, &download, "GET", "", 200), payload);
    call("DELETE", &format!("{members}/{}", reader.id), None, 204);
    denied(&reader);
    call("DELETE", &path, None, 202);
    call("DELETE", &group_path, None, 202);
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn imported_disabled_lfs_and_local_changes_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Postgres::start(root);
    let auth = auth_for(&db, "lfstest");
    let group = root.join("groups");
    fs::create_dir(&group).unwrap();
    fs::write(group.join("_all.ndjson"), "12\n").unwrap();
    fs::write(
        group.join("12.json"),
        json!({"id":12,"name":"Imported","path":"imported","lfs_enabled":false,"project_creation_level":1}).to_string(),
    )
    .unwrap();
    checked(
        db.forge()
            .args([
                "import-groups",
                "--owner",
                "lfstest",
                "--source-root",
                "12",
                "--source",
            ])
            .arg(&group),
    );
    let path = "/api/v4/projects/lfstest%2Fpolicy";
    let (server, base) = serve(db.forge(), root);
    let g = api(&base, "/api/v4/groups/imported", &auth, "GET", None, 200);
    assert_eq!(g["lfs_enabled"], false);
    let inherited = api(
        &base,
        "/api/v4/projects",
        &auth,
        "POST",
        Some(json!({"name":"child","namespace_id":g["id"]})),
        201,
    );
    assert_eq!(inherited["lfs_enabled"], false);
    let p = api(
        &base,
        "/api/v4/projects",
        &auth,
        "POST",
        Some(json!({"name":"policy"})),
        201,
    );
    assert_eq!(p["lfs_enabled"], true);
    let edited = api(
        &base,
        "/api/v4/projects",
        &auth,
        "POST",
        Some(json!({"name":"edited"})),
        201,
    );
    let edited_path = format!("/api/v4/projects/{}", edited["id"]);
    api(
        &base,
        &edited_path,
        &auth,
        "PUT",
        Some(json!({"lfs_enabled":false})),
        200,
    );
    drop(server);
    let policy = root.join("policy.json");
    fs::write(&policy, json!({"id":13,"lfs_enabled":false}).to_string()).unwrap();
    let import = || {
        let report = checked(
            db.forge()
                .args([
                    "import-project-policies",
                    "--owner",
                    "lfstest",
                    "--name",
                    "policy",
                    "--source-project",
                    "13",
                    "--source",
                ])
                .arg(root)
                .arg("--project-api")
                .arg(&policy),
        );
        serde_json::from_slice::<Value>(&report).unwrap()["fields"]["lfs_enabled"].clone()
    };
    assert_eq!(
        import(),
        json!({"source":false,"target":false,"status":"matched"})
    );
    let (server, base) = serve(db.forge(), root);
    assert_eq!(
        api(&base, path, &auth, "GET", None, 200)["lfs_enabled"],
        false
    );
    api(
        &base,
        path,
        &auth,
        "PUT",
        Some(json!({"lfs_enabled":true})),
        200,
    );
    drop(server);
    assert_eq!(
        import(),
        json!({"source":false,"target":true,"status":"local_value_changed"})
    );
    let (_server, base) = serve(db.forge(), root);
    assert_eq!(
        api(&base, &edited_path, &auth, "GET", None, 200)["lfs_enabled"],
        false
    );
    assert_eq!(
        api(&base, path, &auth, "GET", None, 200)["lfs_enabled"],
        true
    );
}
