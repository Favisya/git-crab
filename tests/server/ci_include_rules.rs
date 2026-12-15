use super::{Postgres, checked, request, serve};
use serde_json::{Value, json};
use std::fs;

#[test]
#[ignore = "requires local PostgreSQL executables and curl"]
fn static_lint_uses_plain_include_variables_with_project_permissions() {
    let root = tempfile::Builder::new()
        .prefix("forge-lint-rules-")
        .tempdir()
        .unwrap();
    let postgres = Postgres::start(root.path());
    let auth = |actor: &str| {
        let token =
            String::from_utf8(checked(postgres.forge().args(["create-user", actor]))).unwrap();
        let path = root.path().join(actor);
        fs::write(&path, format!("PRIVATE-TOKEN: {}\n", token.trim())).unwrap();
        format!("@{}", path.display())
    };
    let owner = auth("owner");
    let member = auth("member");
    checked(postgres.forge().args(["grant-instance-admin", "owner"]));
    let (_app, base) = serve(postgres.forge(), root.path());
    let call = |method: &str, path: &str, actor: &str, input: Value, expected: u16| {
        let input = input.to_string();
        let mut options = vec!["--request", method, "--header", actor];
        if method != "GET" {
            options.extend(["--json", &input]);
        }
        let (status, body) = request(&base, &format!("/api/v4{path}"), &options);
        assert_eq!(status, expected, "{method} {path}: {body}");
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let outer = call(
        "POST",
        "/groups",
        &owner,
        json!({"name":"outer", "path":"outer"}),
        201,
    );
    let inner = call(
        "POST",
        "/groups",
        &owner,
        json!({"name":"inner", "path":"inner", "parent_id":outer["id"]}),
        201,
    );
    let project = call(
        "POST",
        "/projects",
        &owner,
        json!({"name":"consumer", "namespace_id":inner["id"], "initialize_with_readme":true}),
        201,
    );
    let library = call(
        "POST",
        "/projects",
        &owner,
        json!({"name":"library", "visibility":"public", "initialize_with_readme":true}),
        201,
    );
    let scope = format!("/projects/{}", project["id"]);
    let revision = call(
        "POST",
        &format!("/projects/{}/repository/commits", library["id"]),
        &owner,
        json!({"branch":"main", "commit_message":"CI include fixture", "actions":[
            {"action":"create", "file_path":"include.yml", "content":"selected: {script: echo selected}\n"}
        ]}),
        201,
    );
    let config = format!(
        r#"include:
  - project: '{}'
    ref: '{}'
    file: /include.yml
    rules:
      - if: '$SELECT == "project" && $GROUP == "inner" && $INSTANCE == "instance"'
  - local: /excluded.yml
    rules:
      - if: '$MASKED || $HIDDEN || $PROTECTED || $FILE || $SCOPED'
verify: {{script: echo verify}}
"#,
        library["path_with_namespace"].as_str().unwrap(),
        revision["id"].as_str().unwrap(),
    );
    call(
        "POST",
        &format!("{scope}/repository/commits"),
        &owner,
        json!({"branch":"main", "commit_message":"CI selection fixture", "actions":[
            {"action":"create", "file_path":".gitlab-ci.yml", "content":config}
        ]}),
        201,
    );

    let outer_variables = format!("/groups/{}/variables", outer["id"]);
    let inner_variables = format!("/groups/{}/variables", inner["id"]);
    let project_variables = format!("{scope}/variables");
    for (path, key, value) in [
        ("/admin/ci/variables", "INSTANCE", "instance"),
        ("/admin/ci/variables", "SELECT", "instance"),
        (&outer_variables, "GROUP", "outer"),
        (&inner_variables, "GROUP", "inner"),
        (&inner_variables, "SELECT", "inner"),
        (&project_variables, "SELECT", "project"),
    ] {
        call(
            "POST",
            path,
            &owner,
            json!({"key":key, "value":value, "raw":true}),
            201,
        );
    }
    for variable in [
        json!({"key":"MASKED", "value":"synthetic-value", "masked":true}),
        json!({"key":"HIDDEN", "value":"synthetic-value", "masked_and_hidden":true}),
        json!({"key":"PROTECTED", "value":"synthetic-value", "protected":true}),
        json!({"key":"FILE", "value":"synthetic-value", "variable_type":"file"}),
        json!({"key":"SCOPED", "value":"synthetic-value", "environment_scope":"production"}),
    ] {
        call("POST", &project_variables, &owner, variable, 201);
    }

    let user = call("GET", "/user", &member, Value::Null, 200);
    let lint = format!("{scope}/ci/lint");
    let existing = format!("{lint}?include_jobs=true");
    let jobs = |lint: Value| {
        assert_eq!(lint["valid"], true, "{}", lint["errors"]);
        let mut jobs: Vec<_> = lint["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|job| job["name"].as_str().unwrap().to_owned())
            .collect();
        jobs.sort();
        jobs
    };
    call(
        "POST",
        &format!("{scope}/members"),
        &owner,
        json!({"user_id":user["id"], "access_level":20}),
        201,
    );
    assert_eq!(
        jobs(call("GET", &existing, &member, Value::Null, 200)),
        ["verify"]
    );
    call(
        "POST",
        &lint,
        &member,
        json!({"content":config, "include_jobs":true}),
        403,
    );
    call(
        "PUT",
        &format!("{scope}/members/{}", user["id"]),
        &owner,
        json!({"access_level":30}),
        200,
    );
    assert_eq!(
        jobs(call("GET", &existing, &member, Value::Null, 200)),
        ["selected", "verify"]
    );
    assert_eq!(
        jobs(call(
            "POST",
            &lint,
            &member,
            json!({"content":config, "include_jobs":true}),
            200
        )),
        ["selected", "verify"]
    );
    let gate = call(
        "POST",
        "/projects",
        &owner,
        json!({"name":"private-gate", "visibility":"private", "initialize_with_readme":true}),
        201,
    );
    let gate_path = gate["path_with_namespace"].as_str().unwrap();
    call(
        "POST",
        &project_variables,
        &owner,
        json!({"key":"GATE_REPO", "value":gate_path}),
        201,
    );
    let pipeline_ids = |rows: Value| {
        rows.as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect::<Vec<_>>()
    };
    let pipelines = format!("{scope}/pipelines?source=api");
    let before = pipeline_ids(call("GET", &pipelines, &owner, Value::Null, 200));
    for (actor, target, reference, expected) in [
        (
            &member,
            gate_path,
            "main",
            format!("include:rules:exists:project `{gate_path}` not found or access denied"),
        ),
        (
            &member,
            "$GATE_REPO",
            "main",
            "include:rules:exists:project `$GATE_REPO` not found or access denied".to_string(),
        ),
        (
            &owner,
            gate_path,
            "missing-ref",
            format!(
                "include:rules:exists:ref `missing-ref` is not a valid ref in project `{gate_path}`"
            ),
        ),
    ] {
        let content = format!(
            "include:\n  - project: '{}'\n    ref: '{}'\n    file: /include.yml\n    rules:\n      - exists: {{project: '{}', ref: '{}', paths: [README.md]}}\nverify: {{script: echo verify}}\n",
            library["path_with_namespace"].as_str().unwrap(),
            revision["id"].as_str().unwrap(),
            target,
            reference,
        );
        let body = call(
            "POST",
            &lint,
            actor,
            json!({"content":content,"include_jobs":true}),
            200,
        );
        assert_eq!(body["valid"], false);
        assert_eq!(body["jobs"], json!([]));
        assert_eq!(body["errors"], json!([expected]));
    }
    assert_eq!(
        pipeline_ids(call("GET", &pipelines, &owner, Value::Null, 200)),
        before
    );
    let library_path = library["path_with_namespace"].as_str().unwrap();
    let moved = call(
        "POST",
        &format!("/projects/{}/repository/commits", library["id"]),
        &owner,
        json!({"branch":"main", "commit_message":"Move included main", "actions":[
            {"action":"update", "file_path":"include.yml", "content":"moved: {script: echo moved}\n"}
        ]}),
        201,
    );
    assert_ne!(moved["id"], revision["id"]);
    let include_ref = |reference| {
        let config = json!({
            "include": {"project":library_path, "file":"include.yml", "ref":reference},
            "verify":{"script":"echo verify"}
        });
        call(
            "POST",
            &lint,
            &owner,
            json!({"content":config.to_string(),"include_jobs":true}),
            200,
        )
    };
    for reference in [Value::Null, json!(false), json!("HEAD")] {
        assert_eq!(jobs(include_ref(reference)), ["moved", "verify"]);
    }
    assert_eq!(
        jobs(include_ref(revision["id"].clone())),
        ["selected", "verify"]
    );
    for reference in [json!(""), json!(true)] {
        assert_eq!(include_ref(reference)["valid"], false);
    }
    let unauthorized = json!({
        "include":{"project":gate_path,"file":"README.md","ref":null},
        "verify":{"script":"echo verify"}
    });
    let body = call(
        "POST",
        &lint,
        &member,
        json!({"content":unauthorized.to_string(),"include_jobs":true}),
        200,
    );
    assert_eq!(body["valid"], false);
    assert_eq!(body["jobs"], json!([]));
    assert!(
        body["errors"][0]
            .as_str()
            .unwrap()
            .contains("not found or access denied")
    );
    let before = pipeline_ids(call("GET", &pipelines, &owner, Value::Null, 200));
    for (actor, target, reference, expected) in [
        (
            &owner,
            gate_path,
            "",
            format!("Project `{gate_path}` reference `` does not exist!"),
        ),
        (
            &member,
            gate_path,
            "",
            format!(
                "Project `{gate_path}` not found or access denied! Make sure any includes in the pipeline configuration are correctly defined."
            ),
        ),
        (
            &owner,
            "$GATE_REPO",
            "",
            "invalid project include ref".to_string(),
        ),
        (
            &owner,
            gate_path,
            "$CI_QA_REF_NOT_SET",
            "invalid project include ref".to_string(),
        ),
    ] {
        let config = json!({
            "include":{"project":target,"file":"README.md","ref":reference},
            "workflow":{"rules":[{"if":"$CI_PIPELINE_SOURCE == \"api\""}]},
            "verify":{"script":"echo verify"}
        });
        let result = call(
            "POST",
            &lint,
            actor,
            json!({"content":config.to_string(),"include_jobs":true}),
            200,
        );
        assert_eq!(result["valid"], false);
        assert_eq!(result["jobs"], json!([]));
        assert_eq!(result["errors"], json!([expected]));
    }
    assert_eq!(
        pipeline_ids(call("GET", &pipelines, &owner, Value::Null, 200)),
        before
    );
}
