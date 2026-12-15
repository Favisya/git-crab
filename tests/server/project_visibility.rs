use super::{Postgres, checked, request, serve};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{io::Write, process::Command};

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn owner_updates_project_visibility_with_live_access_and_unchanged_refs() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let postgres = Postgres::start(root);
    let account = |username| {
        let token = checked(postgres.forge().args(["create-user", username]));
        let token = std::str::from_utf8(&token).unwrap().trim();
        let credential = STANDARD.encode(format!("{username}:{token}"));
        let mut headers = tempfile::NamedTempFile::new_in(root).unwrap();
        writeln!(headers, "Authorization: Basic {credential}").unwrap();
        let argument = format!("@{}", headers.path().display());
        (headers, argument, credential)
    };
    let (_owner_headers, owner, owner_credential) = account("owner");
    let (_maintainer_headers, maintainer, _) = account("maintainer");
    let (_inherited_headers, inherited, _) = account("inherited");
    let (_reporter_headers, reporter, reporter_credential) = account("reporter");
    let (_outsider_headers, outsider, _) = account("outsider");
    let (app, base) = serve(postgres.forge(), root);
    let api =
        |base: &str, actor: Option<&str>, method, path: &str, data: Option<Value>, expected| {
            let mut options = vec!["-X", method];
            if let Some(actor) = actor {
                options.extend(["-H", actor]);
            }
            let payload = data.map(|data| data.to_string());
            if let Some(payload) = payload.as_deref() {
                options.extend(["--json", payload]);
            }
            let (status, body) = request(base, path, &options);
            assert_eq!(status, expected, "{method} {path}: {body}");
            serde_json::from_str::<Value>(&body).unwrap_or(Value::Null)
        };
    let on =
        |actor, method, path: &str, data, expected| api(&base, actor, method, path, data, expected);
    let owner = Some(owner.as_str());
    let maintainer = Some(maintainer.as_str());
    let reporter = Some(reporter.as_str());
    let inherited = Some(inherited.as_str());
    let outsider = Some(outsider.as_str());
    let post = |path: &str, data| on(owner, "POST", path, Some(data), 201);
    let project = post(
        "/api/v4/projects",
        json!({"name":"visibility", "visibility":"public", "initialize_with_readme":true}),
    );
    let scope = format!("/api/v4/projects/{}", project["id"]);
    let reporter_id = on(reporter, "GET", "/api/v4/user", None, 200)["id"].clone();
    let maintainer_id = on(maintainer, "GET", "/api/v4/user", None, 200)["id"].clone();
    for (user, level) in [(&reporter_id, 20), (&maintainer_id, 40)] {
        post(
            &format!("{scope}/members"),
            json!({"user_id":user, "access_level":level}),
        );
    }
    post(
        &format!("{scope}/repository/branches"),
        json!({"branch":"sample", "ref":"main"}),
    );
    post(
        &format!("{scope}/repository/files/specimen.txt"),
        json!({"branch":"sample", "content":"Ordinary fixture", "commit_message":"Add specimen"}),
    );
    let branch = format!("{scope}/repository/branches/sample");
    let tip = on(owner, "GET", &branch, None, 200)["commit"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let issue = post(
        &format!("{scope}/issues"),
        json!({"title":"Ordinary issue"}),
    );
    let mr = post(
        &format!("{scope}/merge_requests"),
        json!({"title":"Ordinary MR", "source_branch":"sample", "target_branch":"main"}),
    );
    let resources = [
        scope.clone(),
        format!("{scope}/issues/{}", issue["iid"]),
        format!("{scope}/merge_requests/{}", mr["iid"]),
        format!("{scope}/repository/files/specimen.txt?ref=sample"),
    ];
    let refs = |base: &str, credential: Option<&str>| {
        let mut git = Command::new("git");
        if let Some(credential) = credential {
            git.args([
                "-c",
                &format!("http.extraHeader=Authorization: Basic {credential}"),
            ]);
        }
        git.env("GIT_TERMINAL_PROMPT", "0").args([
            "ls-remote",
            &format!("{base}/owner/visibility.git"),
            "refs/heads/sample",
        ]);
        git.output().unwrap()
    };
    let assert_reads = |base: &str, visibility, anonymous_status| {
        for resource in &resources {
            api(base, None, "GET", resource, None, anonymous_status);
            api(base, reporter, "GET", resource, None, 200);
        }
        let persisted = api(base, owner, "GET", &scope, None, 200);
        assert_eq!(persisted["id"], project["id"]);
        assert_eq!(
            persisted["path_with_namespace"],
            project["path_with_namespace"]
        );
        assert_eq!(persisted["visibility"], visibility);
        assert_eq!(
            api(base, reporter, "GET", &branch, None, 200)["commit"]["id"],
            tip
        );
        let expected = format!("{tip}\trefs/heads/sample");
        for auth in [
            Some(owner_credential.as_str()),
            Some(reporter_credential.as_str()),
        ] {
            let result = refs(base, auth);
            assert!(result.status.success());
            assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), expected);
        }
        let anonymous = refs(base, None);
        assert_eq!(anonymous.status.success(), anonymous_status == 200);
        if anonymous_status == 200 {
            assert_eq!(
                String::from_utf8(anonymous.stdout).unwrap().trim(),
                expected
            );
        }
    };

    let original = on(
        maintainer,
        "PUT",
        &scope,
        Some(json!({"topics":["original"]})),
        200,
    );
    assert_eq!(original["topics"], json!(["original"]));
    assert_reads(&base, "public", 200);
    for actor in [maintainer, reporter, outsider] {
        on(
            actor,
            "PUT",
            &scope,
            Some(json!({"visibility":"private", "topics":["rejected"]})),
            403,
        );
    }
    on(
        maintainer,
        "PUT",
        &scope,
        Some(json!({"visibility":"public"})),
        403,
    );
    for value in [json!("PUBLIC"), json!(null), json!(false)] {
        on(
            owner,
            "PUT",
            &scope,
            Some(json!({"visibility":value, "topics":["rejected"]})),
            400,
        );
    }
    assert_eq!(
        on(owner, "GET", &scope, None, 200)["topics"],
        json!(["original"])
    );
    on(
        owner,
        "PUT",
        &scope,
        Some(json!({"visibility":"private","topics":["updated"]})),
        200,
    );
    assert_reads(&base, "private", 404);
    on(
        owner,
        "PUT",
        &scope,
        Some(json!({"visibility":"internal"})),
        200,
    );
    assert_reads(&base, "internal", 404);
    on(
        owner,
        "PUT",
        &scope,
        Some(json!({"visibility":"public"})),
        200,
    );
    assert_reads(&base, "public", 200);
    on(
        owner,
        "PUT",
        &scope,
        Some(json!({"visibility":"private"})),
        200,
    );

    let inherited_id = on(inherited, "GET", "/api/v4/user", None, 200)["id"].clone();
    for ceiling in ["internal", "private"] {
        let parent = post(
            "/api/v4/groups",
            json!({
                "name":format!("{ceiling}-parent"), "path":format!("{ceiling}-parent"), "visibility":ceiling
            }),
        );
        let parent_path = format!("/api/v4/groups/{}", parent["id"]);
        post(
            &format!("{parent_path}/members"),
            json!({"user_id":inherited_id, "access_level":50}),
        );
        post(
            &format!("{parent_path}/members"),
            json!({"user_id":maintainer_id, "access_level":40}),
        );
        let child = post(
            "/api/v4/groups",
            json!({
                "name":"child", "path":"child", "parent_id":parent["id"], "visibility":ceiling
            }),
        );
        let nested = post(
            "/api/v4/projects",
            json!({
                "name":"nested", "namespace_id":child["id"], "visibility":"private", "topics":["original"]
            }),
        );
        let nested_scope = format!("/api/v4/projects/{}", nested["id"]);
        on(
            maintainer,
            "PUT",
            &nested_scope,
            Some(json!({"visibility":"private","topics":["rejected"]})),
            403,
        );
        on(
            inherited,
            "PUT",
            &nested_scope,
            Some(json!({"visibility":ceiling})),
            200,
        );
        on(
            inherited,
            "PUT",
            &nested_scope,
            Some(json!({"visibility":"public","topics":["rejected"]})),
            400,
        );
        let stored = on(owner, "GET", &nested_scope, None, 200);
        assert_eq!(stored["visibility"], ceiling);
        assert_eq!(stored["topics"], json!(["original"]));
        if ceiling == "private" {
            on(
                inherited,
                "PUT",
                &nested_scope,
                Some(json!({"visibility":"internal"})),
                400,
            );
        }
    }

    drop(app);
    let (_app, restarted) = serve(postgres.forge(), root);
    assert_reads(&restarted, "private", 404);
    assert_eq!(
        api(&restarted, owner, "GET", &scope, None, 200)["topics"],
        json!(["updated"])
    );
}
