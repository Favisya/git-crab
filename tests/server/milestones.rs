use super::{
    Postgres,
    deploy_keys::{api, auth_for},
    request, serve,
};
use serde_json::{Value, json};

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn planner_can_manage_milestones_with_direct_or_inherited_access() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let db = Postgres::start(root);
    let owner = auth_for(&db, "owner");
    let actors = [
        (10, auth_for(&db, "guestuser")),
        (15, auth_for(&db, "planneruser")),
        (20, auth_for(&db, "reporteruser")),
    ];
    let (_app, base) = serve(db.forge(), root);
    let create = |path: &str, data: Value| {
        api(&base, path, &owner, "POST", Some(data), 201)["id"]
            .as_i64()
            .unwrap()
    };
    let group = create(
        "/api/v4/groups",
        json!({"name":"Planning","path":"planning"}),
    );
    let inherited = create(
        "/api/v4/projects",
        json!({"name":"inherited","namespace_id":group}),
    );
    let direct = create("/api/v4/projects", json!({"name":"direct"}));
    let group = format!("/api/v4/groups/{group}");
    let inherited = format!("/api/v4/projects/{inherited}");
    let direct = format!("/api/v4/projects/{direct}");
    for (level, auth) in actors {
        let id = api(&base, "/api/v4/user", &auth, "GET", None, 200)["id"].clone();
        for scope in [&group, &direct] {
            api(
                &base,
                &format!("{scope}/members"),
                &owner,
                "POST",
                Some(json!({"user_id":id,"access_level":level})),
                201,
            );
        }
        for (kind, scope) in [
            ("group", &group),
            ("direct", &direct),
            ("inherited", &inherited),
        ] {
            let path = format!("{scope}/milestones");
            let title = format!("{kind}-{level}");
            let original = json!({"title":format!("Original {title}")});
            let item = format!("{path}/{}", create(&path, original.clone()));
            let expected = |success| if level == 10 { 403 } else { success };
            api(
                &base,
                &path,
                &auth,
                "POST",
                Some(json!({"title":title})),
                expected(201),
            );
            let edited = json!({"title":format!("Edited {title}")});
            api(
                &base,
                &item,
                &auth,
                "PUT",
                Some(edited.clone()),
                expected(200),
            );
            let stored = api(&base, &item, &owner, "GET", None, 200);
            let expected_record = if level == 10 { original } else { edited };
            assert_eq!(stored["title"], expected_record["title"]);
            api(&base, &item, &auth, "DELETE", None, expected(204));
            api(
                &base,
                &item,
                &owner,
                "GET",
                None,
                if level == 10 { 200 } else { 404 },
            );
        }
    }
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn title_conflicts_follow_group_ancestry_and_dates_are_atomic() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let postgres = Postgres::start(root);
    let headers = auth_for(&postgres, "owner");
    let auth = format!("@{}", headers.path().display());
    let (_app, base) = serve(postgres.forge(), root);
    let write = |method: &str, path: &str, data: Value| {
        let (status, result) = request(
            &base,
            path,
            &["-H", &auth, "-X", method, "--json", &data.to_string()],
        );
        (status, serde_json::from_str::<Value>(&result).unwrap())
    };
    let create = |path: &str, data| {
        let (status, result) = write("POST", path, data);
        assert_eq!(status, 201, "{path}: {result}");
        result["id"].as_i64().unwrap()
    };
    let parent = create("/api/v4/groups", json!({"name":"Parent","path":"parent"}));
    let child = create(
        "/api/v4/groups",
        json!({"name":"Child","path":"child","parent_id":parent}),
    );
    let group = format!("/api/v4/groups/{parent}/milestones");
    let subgroup = format!("/api/v4/groups/{child}/milestones");
    let project = |name: &str| {
        let id = create(
            "/api/v4/projects",
            json!({"name":name,"namespace_id":child}),
        );
        format!("/api/v4/projects/{id}/milestones")
    };
    let first = project("first");
    let second = project("second");
    let release = json!({"title":"Release"});
    let one = create(&first, release.clone());
    create(&first, json!({"title":"Я".repeat(255)}));
    create(&second, release.clone());
    create(&first, json!({"title":"release"}));
    for path in [&first, &group, &subgroup] {
        assert_eq!(
            write("POST", path, release.clone()),
            (
                400,
                json!({
                    "message":r#"Failed to create milestone {:title=>["already being used for another group or project milestone."]}"#
                })
            )
        );
    }
    let sprint = create(
        &group,
        json!({"title":"Sprint","start_date":"2031-02-01","due_date":"2031-02-02"}),
    );
    for path in [&first, &subgroup] {
        assert_eq!(write("POST", path, json!({"title":"Sprint"})).0, 400);
    }
    let path = format!("{group}/{sprint}");
    assert_eq!(write("PUT", &path, release).0, 400);
    assert_eq!(
        write("PUT", &format!("{first}/{one}"), json!({"title":"Sprint"})).0,
        400
    );
    assert_eq!(
        write(
            "PUT",
            &format!("{first}/{sprint}"),
            json!({"title":"Other"})
        )
        .0,
        404
    );
    assert_eq!(
        write(
            "PUT",
            &path,
            json!({"due_date":"2031-02-01","title":"Rollback"})
        ),
        (
            400,
            json!({
                "message":r#"Failed to update milestone {:due_date=>["must be greater than start date"]}"#
            })
        )
    );
    let (status, saved) = write("PUT", &path, json!({"description":"Checked"}));
    assert_eq!(status, 200);
    assert_eq!(saved["title"], "Sprint");
    assert_eq!(saved["due_date"], "2031-02-02");
    let (status, cleared) = write("PUT", &path, json!({"due_date":"bad"}));
    assert_eq!(status, 200);
    assert!(cleared["due_date"].is_null());
    assert_eq!(cleared["start_date"], "2031-02-01");
    let (status, timed) = write("PUT", &path, json!({"start_date":"2031-02-05T12:00:00Z"}));
    assert_eq!(status, 200);
    assert_eq!(timed["start_date"], "2031-02-05");
    assert_eq!(
        write(
            "PUT",
            &path,
            json!({"start_date":"10000-01-02","due_date":"10000-01-01"})
        ),
        (
            400,
            json!({
                "message":r#"Failed to update milestone {:due_date=>["must be greater than start date", "date must not be after 9999-12-31"], :start_date=>["date must not be after 9999-12-31"]}"#
            })
        )
    );

    let barrier = std::sync::Barrier::new(2);
    let concurrent = |path: &str| {
        barrier.wait();
        write("POST", path, json!({"title":"Concurrent"})).0
    };
    std::thread::scope(|tasks| {
        let parent = tasks.spawn(|| concurrent(&group));
        let project = tasks.spawn(|| concurrent(&first));
        let mut results = [parent.join().unwrap(), project.join().unwrap()];
        results.sort_unstable();
        assert_eq!(results, [201, 400]);
    });
}
