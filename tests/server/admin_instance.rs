use super::{
    Postgres, checked,
    deploy_keys::{api, auth_for},
    integration_commands::{body, field, login},
    request, serve, wait_for,
};
use serde_json::json;
use std::{io::Write, process::Command};

const SETTINGS: &str = "/api/v4/application/settings";
const USERS: &str = "/api/v4/users";

fn sql(db: &Postgres, statement: &str) -> String {
    let output = checked(Command::new("psql").args([
        "-X",
        "-v",
        "ON_ERROR_STOP=1",
        "-d",
        db.dsn.as_str(),
        "-Atq",
        "-c",
        statement,
    ]));
    String::from_utf8(output).unwrap().trim().to_owned()
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn admin_limits_blocking_and_recovery_follow_live_credentials() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let db = Postgres::start(root);
    let admin = auth_for(&db, "operator");
    let owner = auth_for(&db, "owner");
    checked(db.forge().args(["grant-instance-admin", "operator"]));
    let (_app, base) = serve(db.forge(), root);
    let get = |path: &str| api(&base, path, &admin, "GET", None, 200);
    let settings = get(SETTINGS);
    assert_eq!(settings["deletion_adjourned_period"], 30);
    api(&base, SETTINGS, &owner, "GET", None, 403);
    api(
        &base,
        SETTINGS,
        &owner,
        "PUT",
        Some(json!({"signup_enabled":false})),
        403,
    );
    let owner_id = api(&base, "/api/v4/user", &owner, "GET", None, 200)["id"].clone();
    let own = format!("{USERS}/{owner_id}");
    for actor in [&owner, &admin] {
        api(&base, &own, actor, "PUT", Some(json!({"admin":true})), 403);
    }
    assert_eq!(get(&own)["is_admin"], false);
    let admin_id = get("/api/v4/user")["id"].clone();
    api(
        &base,
        &format!("{USERS}/{admin_id}/block"),
        &admin,
        "POST",
        None,
        403,
    );
    for value in [0, 91] {
        api(
            &base,
            SETTINGS,
            &admin,
            "PUT",
            Some(json!({"deletion_adjourned_period":value,"signup_enabled":false})),
            400,
        );
        assert_eq!(get(SETTINGS), settings);
    }
    let edited = api(
        &base,
        SETTINGS,
        &admin,
        "PUT",
        Some(json!({
        "deletion_adjourned_period":7,"signup_enabled":false,"default_projects_limit":0,
        "can_create_group":false,"minimum_password_length":16})),
        200,
    );
    assert_eq!(edited["deletion_adjourned_period"], 7);
    assert_eq!(sql(&db, "SELECT forge_deletion_days()"), "7");
    assert_eq!(request(&base, "/users/sign_up", &[]).0, 404);
    assert!(
        !request(&base, "/users/sign_in", &[])
            .1
            .contains("register-link")
    );
    assert_eq!(
        get(&own)["projects_limit"],
        settings["default_projects_limit"]
    );
    let mut payload = json!({"name":"Synthetic user","username":"learner","email":"learner@example.invalid","skip_confirmation":true,"password":"too-short"});
    api(&base, USERS, &admin, "POST", Some(payload.clone()), 400);
    payload["password"] = json!("Synthetic test password");
    api(&base, USERS, &owner, "POST", Some(payload.clone()), 403);
    payload["admin"] = json!(true);
    api(&base, USERS, &admin, "POST", Some(payload.clone()), 403);
    payload["admin"] = json!(false);
    let account = api(&base, USERS, &admin, "POST", Some(payload), 201);
    assert_eq!(account["projects_limit"], 0);
    assert_eq!(account["can_create_group"], false);
    let path = format!("{USERS}/{}", account["id"]);
    let credential = api(
        &base,
        &format!("{path}/personal_access_tokens"),
        &admin,
        "POST",
        Some(json!({"name":"live","scopes":["api"]})),
        201,
    );
    let mut learner = tempfile::NamedTempFile::new().unwrap();
    writeln!(
        learner,
        "Private-Token: {}",
        credential["token"].as_str().unwrap()
    )
    .unwrap();
    let create = |name: &str, status| {
        api(
            &base,
            "/api/v4/projects",
            &learner,
            "POST",
            Some(json!({"name":name})),
            status,
        )
    };
    create("over-quota", 403);
    api(
        &base,
        "/api/v4/groups",
        &learner,
        "POST",
        Some(json!({"path":"no-group","name":"No group"})),
        403,
    );
    api(
        &base,
        &path,
        &admin,
        "PUT",
        Some(json!({"projects_limit":-1})),
        400,
    );
    api(
        &base,
        &path,
        &admin,
        "PUT",
        Some(json!({"projects_limit":1,"can_create_group":true})),
        200,
    );
    create("personal", 201);
    create("second", 403);
    assert_eq!(get(&path)["can_create_project"], false);
    let public = api(&base, &path, &owner, "GET", None, 200);
    assert!(public.get("projects_limit").is_none());
    sql(&db,"WITH project AS (SELECT id FROM projects WHERE name='personal'),
        pipeline AS (INSERT INTO ci_pipelines (iid,project_id,sha,branch,actor,status,source,checkout_id)
            SELECT 1,id,repeat('a',40),'main','learner','pending','api',gen_random_uuid() FROM project RETURNING id),
        job AS (INSERT INTO ci_jobs(pipeline_id,name,stage,stage_index,script,after_script,tags,status)
            SELECT id,'probe','test',0,ARRAY['echo fixture'],'{}','{}','pending' FROM pipeline)
        INSERT INTO ci_pipeline_schedules(project_id,owner,description,reference,cron,next_run_at)
            SELECT id,'learner','test','main','0 0 * * *',now()+interval '1 day' FROM project");
    let jar = root.join("learner.cookies");
    let jar = jar.to_str().unwrap();
    login(&db, &base, "learner", jar);
    let block = format!("{path}/block");
    api(&base, &block, &owner, "POST", None, 403);
    assert_eq!(api(&base, &block, &admin, "POST", None, 201), true);
    api(&base, &block, &admin, "POST", None, 201);
    assert_eq!(get(&path)["state"], "blocked");
    assert_eq!(get("/api/v4/users?username=learner&active=true"), json!([]));
    assert_eq!(
        get("/api/v4/users?username=learner&blocked=true")[0]["state"],
        "blocked"
    );
    api(&base, "/api/v4/user", &learner, "GET", None, 403);
    let token_path = format!("/api/v4/personal_access_tokens/{}", credential["id"]);
    assert_eq!(get(&token_path)["active"], true);
    wait_for(30, "blocked user's pipelines and schedules", || {
        (sql(&db,"SELECT status||':'||failure_reason FROM ci_jobs WHERE name='probe' AND NOT EXISTS(SELECT FROM ci_pipeline_schedules WHERE owner='learner' AND active)")=="failed:user_blocked").then_some(())
    });
    let unblock = format!("{path}/unblock");
    assert_eq!(api(&base, &unblock, &admin, "POST", None, 201), true);
    assert_eq!(api(&base, &unblock, &admin, "POST", None, 201), false);
    assert_eq!(
        api(&base, "/api/v4/user", &learner, "GET", None, 200)["state"],
        "active"
    );
    assert_eq!(request(&base, "/admin/users", &["-b", jar]).0, 302);
    let attrs = format!("{path}/custom_attributes");
    api(&base, &attrs, &owner, "GET", None, 403);
    let logged = get(&attrs);
    assert_eq!(logged[0]["key"], "blocked_by");
    assert_eq!(logged[1]["key"], "unblocked_by");
    assert!(
        logged[1]["value"]
            .as_str()
            .unwrap()
            .starts_with("operator/")
    );
    assert_eq!(
        sql(
            &db,
            "SELECT count(*) FROM instance_admin_events WHERE action IN ('blocked_by','unblocked_by')"
        ),
        "2"
    );
    assert_eq!(
        sql(
            &db,
            "SELECT count(*) FROM ci_pipeline_schedules WHERE owner='learner' AND active"
        ),
        "0"
    );
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn browser_admin_forms_require_same_origin_session_and_a_current_instance_grant() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let db = Postgres::start(root);
    let admin = auth_for(&db, "operator");
    checked(db.forge().args(["grant-instance-admin", "operator"]));
    let (_app, base) = serve(db.forge(), root);
    let jar = root.join("admin.cookies");
    let jar = jar.to_str().unwrap();
    login(&db, &base, "operator", jar);
    let page = |path: &str| request(&base, path, &["-b", jar]);
    let (status, new) = page("/admin/users/new");
    assert_eq!(status, 200);
    let csrf = field(&new, r#"name="csrf-token" content=""#);
    let submit = |path: &str, origin: &str, values: &[(&str, &str)]| {
        let file = body(values);
        request(
            &base,
            path,
            &[
                "-b",
                jar,
                "-H",
                &format!("Origin: {origin}"),
                "--data-binary",
                &format!("@{}", file.path().display()),
            ],
        )
        .0
    };
    let values = [
        ("authenticity_token", csrf),
        ("user[name]", "A <B>"),
        ("user[email]", "new@example.invalid"),
        ("user[username]", "newaccount"),
        ("user[projects_limit]", "5"),
        ("user[can_create_group]", "0"),
    ];
    assert_eq!(
        submit("/admin/users", "https://invalid.example", &values),
        403
    );
    assert_eq!(submit("/admin/users", &base, &values[1..]), 403);
    assert_eq!(submit("/admin/users", &base, &values), 302);
    let path = "/admin/users/newaccount";
    let view = page(path).1;
    assert!(view.contains("A &lt;B&gt;"));
    assert_eq!(
        submit(
            path,
            &base,
            &[("authenticity_token", csrf), ("user[projects_limit]", "4")]
        ),
        302
    );
    let action = |verb: &str| {
        submit(
            &format!("{path}/{verb}"),
            &base,
            &[("authenticity_token", csrf), ("_method", "put")],
        )
    };
    assert_eq!(action("block"), 302);
    assert!(page(path).1.contains("Unblock"));
    assert_eq!(action("unblock"), 302);
    let save = || {
        submit(
            "/admin/application_settings/general",
            &base,
            &[
                ("authenticity_token", csrf),
                ("application_setting[default_projects_limit]", "6"),
            ],
        )
    };
    assert_eq!(save(), 302);
    assert_eq!(
        api(&base, SETTINGS, &admin, "GET", None, 200)["default_projects_limit"],
        6
    );
    checked(db.forge().args(["revoke-instance-admin", "operator"]));
    assert_eq!(page("/admin").0, 404);
    assert_eq!(save(), 404);
    assert_eq!(action("block"), 404);
    assert_eq!(
        sql(
            &db,
            "SELECT projects_limit FROM accounts WHERE username='newaccount' AND NOT blocked"
        ),
        "4"
    );
}
