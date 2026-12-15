use super::{
    Postgres, checked,
    deploy_keys::{api, auth_for},
    request, serve,
};
use serde_json::{Value, json};
use std::process::Command;

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn project_users_follow_live_membership_and_account_visibility() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "owner");
    let guest = auth_for(&db, "devops");
    let developer = auth_for(&db, "dev");
    let outsider = auth_for(&db, "outsider");
    checked(
        db.forge()
            .args(["set-primary-email", "dev", "hidden@example.invalid"]),
    );
    checked(
        db.forge()
            .args(["set-primary-email", "devops", "shown@example.invalid"]),
    );
    checked(Command::new("psql").args([
        "-Xq",
        "-v",
        "ON_ERROR_STOP=1",
        db.dsn.as_str(),
        "-c",
        "UPDATE accounts SET display_name='Amber Cedar', public_email=primary_email,
            login_locked_until=now()+interval '10 minutes' WHERE username='devops'",
    ]));
    let (_app, base) = serve(db.forge(), root.path());
    let create = |path: &str, body| api(&base, path, &owner, "POST", Some(body), 201);
    let get = |path: &str, user| api(&base, path, user, "GET", None, 200);
    let group = create("/api/v4/groups", json!({"name":"Team", "path":"team"}));
    let project = create(
        "/api/v4/projects",
        json!({"name":"sample", "namespace_id":group["id"]}),
    );
    let grants = json!([{
        "access":"SelectedMemberships", "resource":{"type":"Project","id":project["id"]},
        "permissions":["read_project"]
    }]);
    checked(Command::new("psql").args([
        "-Xq", "-v", "ON_ERROR_STOP=1", db.dsn.as_str(), "-c",
        &format!("INSERT INTO personal_access_tokens(username,name,digest,scopes,expires_at,granular_scopes)
                  VALUES('owner','selected',sha256('selected'::bytea),'{{}}',CURRENT_DATE+7,'{grants}')"),
    ]));
    let selected = ["--header", "PRIVATE-TOKEN: selected"];
    let project = format!("/api/v4/projects/{}", project["id"]);
    let users = format!("{project}/users");
    let members = format!("/api/v4/groups/{}/members", group["id"]);
    let owner_id = get("/api/v4/user", &owner)["id"].as_i64().unwrap();
    let guest_id = get("/api/v4/user", &guest)["id"].as_i64().unwrap();
    let dev_id = get("/api/v4/user", &developer)["id"].as_i64().unwrap();
    create(&members, json!({"user_id":dev_id, "access_level":20}));
    create(
        &format!("{project}/members"),
        json!({"user_id":dev_id, "access_level":30}),
    );
    create(
        &format!("{project}/members"),
        json!({"user_id":guest_id, "access_level":10}),
    );
    api(&base, &users, &outsider, "GET", None, 404);
    assert_eq!(request(&base, &users, &[]).0, 404);
    let team = get(&users, &developer);
    assert_eq!(get("/api/v4/projects/team%2Fsample/users", &guest), team);
    assert_eq!(team.as_array().unwrap().len(), 3);
    assert_eq!(team[0]["id"], owner_id);
    assert_eq!(team[1]["id"], guest_id);
    assert_eq!(team[1]["name"], "Amber Cedar");
    assert_eq!(team[1]["locked"], true);
    assert_eq!(request(&base, &users, &selected).0, 200);
    assert_eq!(team[1]["public_email"], "shown@example.invalid");
    assert_eq!(team[2]["id"], dev_id);
    assert_eq!(team[2]["username"], "dev");
    assert_eq!(team[2]["state"], "active");
    assert!(team[2]["public_email"].is_null());
    for key in ["email", "external", "access_level", "is_admin"] {
        assert!(team[2].get(key).is_none());
    }
    let list = |query: &str| get(&format!("{users}?{query}"), &developer);
    assert_eq!(list("search=%40DeV"), json!([team[2], team[1]]));
    assert_eq!(list("search=de"), json!([]));
    assert_eq!(list("search=cEd+amb"), json!([team[1]]));
    assert_eq!(list("search=%22cEd+amb%22"), json!([]));
    assert_eq!(list("search=De_"), json!([]));
    assert_eq!(list("search=shown%40example.invalid"), json!([team[1]]));
    assert_eq!(list("search=hidden%40example.invalid"), json!([]));
    assert_eq!(
        list(&format!("skip_users={owner_id},{dev_id}")),
        json!([team[1]])
    );
    assert_eq!(
        list(&format!(
            "skip_users%5B%5D={guest_id}&skip_users%5B%5D={owner_id}"
        )),
        json!([team[2]])
    );
    let (status, page) = request(
        &base,
        &format!("{users}?skip_users={owner_id}&per_page=1&page=2"),
        &[
            "--include",
            "--header",
            &format!("@{}", developer.path().display()),
        ],
    );
    assert_eq!(status, 200);
    let (headers, page) = page.split_once("\r\n\r\n").unwrap();
    assert!(
        headers
            .lines()
            .any(|line| line.eq_ignore_ascii_case("x-total: 2"))
    );
    assert_eq!(
        serde_json::from_str::<Value>(page).unwrap(),
        json!([team[2]])
    );

    api(
        &base,
        &format!("{project}/members/{dev_id}"),
        &owner,
        "DELETE",
        None,
        204,
    );
    assert_eq!(get(&users, &developer), team);
    api(
        &base,
        &format!("{members}/{dev_id}"),
        &owner,
        "DELETE",
        None,
        204,
    );
    api(&base, &users, &developer, "GET", None, 404);
    assert_eq!(get(&users, &owner), json!([team[0], team[1]]));

    let public = create(
        "/api/v4/projects",
        json!({"name":"open", "visibility":"public"}),
    );
    let public = format!("/api/v4/projects/{}", public["id"]);
    let expires = chrono::Utc::now().date_naive() + chrono::Days::new(7);
    create(
        &format!("{public}/access_tokens"),
        json!({
            "name":"project-bot", "scopes":["read_api"], "access_level":20, "expires_at":expires
        }),
    );
    let users = format!("{public}/users");
    assert_eq!(request(&base, &users, &selected).0, 403);
    let mut expected = get(&users, &owner);
    assert_eq!(expected[0], team[0]);
    assert_eq!(expected[1]["name"], "project-bot");
    expected[1]["name"] = json!("****");
    let (status, body) = request(&base, &users, &[]);
    assert_eq!(status, 200);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), expected);
}
