use super::{Postgres, checked, request, serve};
use axum::{Router, routing::get};
use serde_json::{Value, json};
use std::fs;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires local PostgreSQL executables and curl"]
async fn root_spec_include_loads_input_files_without_merging_jobs_or_widening_access() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote = format!("http://{}", listener.local_addr().unwrap());
    let remote_header = format!(
        "spec:\n  include: [{{remote: '{remote}/inputs.yml'}}]\n---\nremote_job: {{script: 'echo $[[ inputs.remote_value ]]'}}\n"
    );
    let router = Router::new()
        .route(
            "/inputs.yml",
            get(|| async { "inputs:\n  remote_value: {default: remote, options: [remote, checked]}\n" }),
        )
        .route(
            "/nested.yml",
            get(move || {
                let contents = remote_header.clone();
                async move { contents }
            }),
        )
        .route(
            "/mapping-header.yml",
            get(|| async { "spec:\n  include: {}\n---\njob: {script: echo ok}\n" }),
        )
        .route(
            "/fetched-input.yml",
            get({
                let content = format!(
                    "include:\n  - remote: '{remote}/nested.yml'\n    inputs: {{remote_value: invalid}}\n"
                );
                move || {
                    let content = content.clone();
                    async move { content }
                }
            }),
        )
        .route(
            "/local-header.yml",
            get(|| async {
                "spec:\n  include: [{local: /local.yml}]\n---\njob: {script: 'echo $[[ inputs.local_value ]]'}\n"
            }),
        )
        .route(
            "/public-local-header.yml",
            get(|| async {
                "spec:\n  include: [{local: /header.yml}]\n---\njob: {script: 'echo $[[ inputs.mode ]]'}\n"
            }),
        )
        .route(
            "/public-project-header.yml",
            get(|| async {
                "spec:\n  include: [{project: owner/public-library, ref: main, file: /project.yml}]\n---\njob: {script: 'echo $[[ inputs.project_value ]]'}\n"
            }),
        )
        .route(
            "/private-project-header.yml",
            get(|| async {
                "spec:\n  include: [{project: owner/library, ref: main, file: /project.yml}]\n---\njob: {script: 'echo $[[ inputs.project_value ]]'}\n"
            }),
        )
        .route(
            "/implicit-project-ref.yml",
            get(|| async {
                "spec:\n  include: [{project: owner/public-library, file: /project.yml}]\n---\njob: {script: 'echo $[[ inputs.project_value ]]'}\n"
            }),
        );
    let transport = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let root = tempfile::Builder::new()
        .prefix("forge-spec-include-")
        .tempdir()
        .unwrap();
    let pg = Postgres::start(root.path());
    let auth = |actor: &str| {
        let secret = String::from_utf8(checked(pg.forge().args(["create-user", actor]))).unwrap();
        let path = root.path().join(actor);
        fs::write(&path, format!("PRIVATE-TOKEN: {}\n", secret.trim())).unwrap();
        format!("@{}", path.display())
    };
    let owner = auth("owner");
    let peer = auth("peer");
    let mut command = pg.forge();
    command.env("FORGE_CI_REMOTE_INCLUDE_LOCAL_ORIGINS", &remote);
    let (_app, base) = serve(command, root.path());
    let post = |path: &str, actor: &str, payload: Value, expected: u16| {
        let payload = payload.to_string();
        let (status, body) = request(
            &base,
            &format!("/api/v4{path}"),
            &["--header", actor, "--json", &payload],
        );
        assert_eq!(status, expected, "{path}: {body}");
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let project = |name, visibility| {
        post(
            "/projects",
            &owner,
            json!({
                "name": name, "visibility": visibility, "default_branch": "main", "initialize_with_readme": true
            }),
            201,
        )
    };
    let consumer = project("consumer", "private");
    let library = project("library", "private");
    let public_library = project("public-library", "public");
    let scope = format!("/projects/{}", consumer["id"]);
    let commit = |id: &Value, actions: Value| {
        post(
            &format!("/projects/{id}/repository/commits"),
            &owner,
            json!({
                "branch": "main", "commit_message": "Store disposable CI input fixtures", "actions": actions
            }),
            201,
        )
    };
    let public_pin = commit(
        &public_library["id"],
        json!([
            {"action":"create", "file_path":"project.yml", "content":"inputs:\n  project_value: {default: public}\n"},
        ]),
    );
    let consumer_commit = commit(
        &consumer["id"],
        json!([
            {"action":"create", "file_path":"local.yml", "content":"inputs:\n  local_value: {default: local}\n"},
            {"action":"create", "file_path":"extra.yml", "content":"inputs: {}\nextra_job: {script: echo forbidden}\n"},
            {"action":"create", "file_path":"ordinary.yml", "content":"ordinary: {script: echo ordinary}\n"},
            {"action":"create", "file_path":"shared.yml", "content":"inputs:\n  source: {default: consumer}\n"},
        ]),
    );
    let pin = commit(
        &library["id"],
        json!([
            {"action":"create", "file_path":"project.yml", "content":"inputs:\n  project_value: {default: pinned}\n"},
            {"action":"create", "file_path":"shared.yml", "content":"inputs:\n  source: {default: pinned-library}\n"},
            {"action":"create", "file_path":"outer.yml", "content":concat!(
                "spec:\n  include:\n    - local: /shared.yml\n---\n",
                "include: {local: /inner.yml}\nouter: {script: 'echo $[[ inputs.source ]]'}\n"
            )},
            {"action":"create", "file_path":"inner.yml", "content":concat!(
                "spec:\n  include:\n    - local: /shared.yml\n---\n",
                "inner: {script: 'echo $[[ inputs.source ]]'}\n"
            )},
        ]),
    );
    commit(
        &library["id"],
        json!([
            {"action":"update", "file_path":"project.yml", "content":"inputs:\n  project_value: {default: moved}\n"},
            {"action":"update", "file_path":"shared.yml", "content":"inputs:\n  source: {default: moved-library}\n"},
        ]),
    );
    let library_path = library["path_with_namespace"].as_str().unwrap();
    let pin = pin["id"].as_str().unwrap();
    let sources = format!(
        "    - local: /local.yml\n    - project: '{library_path}'\n      ref: '{pin}'\n      file: /project.yml"
    );
    let lint = |actor: &str, content: &str| {
        post(
            &format!("{scope}/ci/lint"),
            actor,
            json!({
                "content": content, "include_jobs": true,
            }),
            200,
        )
    };
    let header_config = |include: &str, script: &str| {
        format!("spec:\n  include: {include}\n---\njob:\n  script: {script}\n")
    };
    let invalid_header_form = "header:spec:include config should be an array or a string";
    for form in ["{}", "{local: /local.yml}", "true", "1"] {
        let result = lint(&owner, &header_config(form, "echo ok"));
        assert_eq!(result["valid"], false);
        assert_eq!(result["errors"], json!([invalid_header_form]));
    }
    for form in ["null", "[]"] {
        let result = lint(&owner, &header_config(form, "echo ok"));
        assert_eq!(result["valid"], true, "{}", result["errors"]);
        assert_eq!(result["jobs"][0]["script"], json!(["echo ok"]));
        assert_eq!(result["includes"], json!([]));
    }
    let string = lint(
        &owner,
        &header_config("/local.yml", "echo $[[ inputs.local_value ]]"),
    );
    assert_eq!(string["valid"], true, "{}", string["errors"]);
    assert_eq!(string["jobs"][0]["script"], json!(["echo local"]));
    let missing = lint(&owner, &header_config("/missing.yml", "echo ok"));
    assert_eq!(missing["valid"], false);
    assert_eq!(
        missing["errors"],
        json!(["Local file `missing.yml` does not exist!"])
    );
    let remote_mapping = lint(
        &owner,
        &format!("include: {{remote: '{remote}/mapping-header.yml'}}\n"),
    );
    assert_eq!(remote_mapping["valid"], false);
    assert_eq!(
        remote_mapping["errors"],
        json!([format!(
            "`{remote}/mapping-header.yml`: {invalid_header_form}"
        )])
    );

    let native = format!(
        r#"spec:
  include:
{sources}
  inputs:
    inline_value:
      rules:
        - if: "$[[ inputs.project_value ]] == 'pinned'"
          default: inline
        - default: fallback
---
build:
  script: echo $[[ inputs.local_value ]] $[[ inputs.project_value ]] $[[ inputs.inline_value ]]
"#
    );
    let result = lint(&owner, &native);
    assert_eq!(result["valid"], true, "{}", result["errors"]);
    assert_eq!(
        result["jobs"][0]["script"],
        json!(["echo local pinned inline"])
    );
    let locations = |result: &Value| {
        result["includes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["location"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(locations(&result), ["local.yml", "project.yml"]);
    let local = &result["includes"][0];
    assert_eq!(local["type"], "local");
    assert_eq!(local["context_project"], consumer["path_with_namespace"]);
    assert_eq!(local["context_sha"], consumer_commit["id"]);
    let external = &result["includes"][1];
    assert_eq!(external["type"], "file");
    assert_eq!(external["context_sha"], consumer_commit["id"]);
    assert_eq!(external["extra"], json!({"project":library_path,"ref":pin}));
    assert!(
        external["raw"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/-/raw/{pin}/project.yml"))
    );

    let with_top_level = native.replacen("---\n", "---\ninclude: {local: /ordinary.yml}\n", 1);
    let result = lint(&owner, &with_top_level);
    assert_eq!(result["valid"], true, "{}", result["errors"]);
    assert_eq!(
        locations(&result),
        ["local.yml", "project.yml", "ordinary.yml"]
    );
    assert!(
        result["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|job| job["name"] == "ordinary")
    );

    let nested = format!(
        r#"include:
  - project: '{library_path}'
    ref: '{pin}'
    file: /outer.yml
  - local: /ordinary.yml
verify: {{script: echo verify}}
"#
    );
    let result = lint(&owner, &nested);
    assert_eq!(result["valid"], true, "{}", result["errors"]);
    assert_eq!(
        locations(&result),
        [
            "outer.yml",
            "ordinary.yml",
            "shared.yml",
            "inner.yml",
            "shared.yml"
        ]
    );
    let jobs = result["jobs"].as_array().unwrap();
    for (job_name, script) in [("outer", "echo consumer"), ("inner", "echo pinned-library")] {
        let job = jobs.iter().find(|job| job["name"] == job_name).unwrap();
        assert_eq!(job["script"], json!([script]));
    }
    let outer_input = &result["includes"][2];
    assert_eq!(
        outer_input["context_project"],
        consumer["path_with_namespace"]
    );
    assert_eq!(outer_input["context_sha"], consumer_commit["id"]);
    let inner_input = &result["includes"][4];
    assert_eq!(inner_input["context_project"], library_path);
    assert_eq!(inner_input["context_sha"], pin);
    assert!(
        inner_input["raw"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/-/raw/{pin}/shared.yml"))
    );

    let remote_file = format!("{remote}/inputs.yml");
    let with_remote = native
        .replace(
            "  inputs:\n",
            &format!("    - remote: '{remote_file}'\n  inputs:\n"),
        )
        .replace(
            "$[[ inputs.inline_value ]]\n",
            "$[[ inputs.inline_value ]] $[[ inputs.remote_value ]]\n",
        );
    let result = lint(&owner, &with_remote);
    assert_eq!(result["valid"], true, "{}", result["errors"]);
    assert_eq!(
        result["jobs"][0]["script"],
        json!(["echo local pinned inline remote"])
    );
    assert_eq!(
        locations(&result),
        ["local.yml", "project.yml", remote_file.as_str()]
    );
    assert_eq!(result["includes"][2]["type"], "remote");

    let nested_remote = format!(
        "include:\n  - remote: '{remote}/nested.yml'\n    inputs: {{remote_value: checked}}\n"
    );
    let result = lint(&owner, &nested_remote);
    assert_eq!(result["valid"], true, "{}", result["errors"]);
    assert_eq!(result["jobs"][0]["script"], json!(["echo checked"]));
    assert_eq!(
        locations(&result),
        [format!("{remote}/nested.yml"), remote_file]
    );
    for include in result["includes"].as_array().unwrap() {
        assert_eq!(include["context_project"], consumer["path_with_namespace"]);
        assert_eq!(include["context_sha"], consumer_commit["id"]);
    }
    let invalid_request = nested_remote.replace("checked", "invalid");
    let invalid = lint(&owner, &invalid_request);
    assert_eq!(
        invalid["errors"],
        json!([format!(
            "`{remote}/nested.yml`: `remote_value` input: `invalid` cannot be used because it is not in the list of allowed options"
        )])
    );
    let redacted_error = json!([format!(
        "`{remote}/nested.yml`: `remote_value` input: provided value is not in the list of allowed options"
    )]);
    let indirect = format!(
        "spec:\n  inputs: {{value: {{default: invalid}}}}\n---\n{}",
        nested_remote.replace("checked", "'$[[ inputs.value ]]'")
    );
    for content in [
        indirect,
        nested_remote.replace("checked", "'$CI_COMMIT_REF_NAME'"),
        format!(
            "variables: {{EXAMPLE: &choice invalid}}\n{}",
            nested_remote.replace("checked", "*choice")
        ),
        format!("include: {{remote: '{remote}/fetched-input.yml'}}\n"),
    ] {
        assert_eq!(lint(&owner, &content)["errors"], redacted_error);
    }
    let public_header = format!("include: {{remote: '{remote}/public-project-header.yml'}}\n");
    let result = lint(&owner, &public_header);
    assert_eq!(result["valid"], true, "{}", result["errors"]);
    assert_eq!(result["jobs"][0]["script"], json!(["echo public"]));
    assert_eq!(
        locations(&result),
        [
            format!("{remote}/public-project-header.yml"),
            "project.yml".into()
        ]
    );
    let external = &result["includes"][1];
    assert_eq!(external["type"], "file");
    assert_eq!(external["context_project"], consumer["path_with_namespace"]);
    assert_eq!(external["context_sha"], consumer_commit["id"]);
    assert_eq!(
        external["extra"],
        json!({"project":public_library["path_with_namespace"],"ref":"main"})
    );
    assert!(external["raw"].as_str().unwrap().ends_with(&format!(
        "/-/raw/{}/project.yml",
        public_pin["id"].as_str().unwrap()
    )));
    let private_header = format!(
        "spec:\n  include: [{{project: owner/library, ref: main, file: /project.yml}}]\n---\ninclude: {{remote: '{remote}/private-project-header.yml'}}\n"
    );
    let result = lint(&owner, &private_header);
    assert_eq!(result["valid"], false);
    assert!(result["includes"].is_null());
    assert!(
        result["errors"][0]
            .as_str()
            .unwrap()
            .contains("Project `owner/library` not found or access denied!"),
        "{}",
        result["errors"]
    );
    let implicit_ref = format!("include: {{remote: '{remote}/implicit-project-ref.yml'}}\n");
    let result = lint(&owner, &implicit_ref);
    assert_eq!(result["valid"], true, "{}", result["errors"]);
    assert_eq!(result["jobs"][0]["script"], json!(["echo public"]));
    assert_eq!(result["includes"][1]["extra"]["ref"], "HEAD");
    assert_eq!(
        result["includes"][1]["context_project"],
        consumer["path_with_namespace"]
    );
    assert_eq!(result["includes"][1]["context_sha"], consumer_commit["id"]);

    let local_header = format!("include: {{remote: '{remote}/local-header.yml'}}\n");
    let result = lint(&owner, &local_header);
    assert_eq!(result["valid"], false);
    assert!(
        result["errors"][0]
            .as_str()
            .unwrap()
            .contains("Local file `local.yml` does not have a public project context")
    );

    let duplicate = native.replace("inline_value:\n", "local_value:\n");
    assert_eq!(
        lint(&owner, &duplicate)["errors"],
        json!([
            "Duplicate input keys found: local_value. Input keys must be unique across all included files and inline specifications."
        ])
    );
    let extra = native.replace("local: /local.yml", "local: /extra.yml");
    assert_eq!(
        lint(&owner, &extra)["errors"],
        json!(["Header include file `extra.yml` contains unknown keys: [:extra_job]"])
    );

    let (status, body) = request(&base, "/api/v4/user", &["--header", &peer]);
    assert_eq!(status, 200);
    let user: Value = serde_json::from_str(&body).unwrap();
    post(
        &format!("{scope}/members"),
        &owner,
        json!({"user_id":user["id"], "access_level":30}),
        201,
    );
    let result = lint(&peer, &native);
    assert_eq!(result["valid"], false);
    assert!(result["includes"].is_null());
    assert_eq!(
        result["errors"],
        json!([format!(
            "Project `{library_path}` not found or access denied! Make sure any includes in the pipeline configuration are correctly defined."
        )])
    );
    let preview_config = native.replace(
        "  inputs:\n",
        "  inputs:\n    ticket: {description: 'Change ticket'}\n",
    );
    commit(
        &consumer["id"],
        json!([
            {"action":"create", "file_path":".gitlab-ci.yml", "content": preview_config},
        ]),
    );
    let preview = |actor: &str| {
        let payload = json!({
            "query": "query($path: ID!) { project(fullPath: $path) { ciPipelineCreationInputs(ref: \"main\") { name type required default description } } }",
            "variables": {"path": consumer["path_with_namespace"]},
        });
        let (status, body) = request(
            &base,
            "/api/graphql",
            &["--header", actor, "--json", &payload.to_string()],
        );
        assert_eq!(status, 200, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let definitions = preview(&owner);
    assert!(definitions.get("errors").is_none(), "{definitions}");
    assert_eq!(
        definitions["data"]["project"]["ciPipelineCreationInputs"],
        json!([
            {"name":"local_value","type":"STRING","required":false,"default":"local","description":null},
            {"name":"project_value","type":"STRING","required":false,"default":"pinned","description":null},
            {"name":"ticket","type":"STRING","required":true,"default":null,"description":"Change ticket"},
            {"name":"inline_value","type":"STRING","required":false,"default":null,"description":null},
        ])
    );
    let denied = preview(&peer);
    assert!(
        denied["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains(&format!(
                "Project `{library_path}` not found or access denied!"
            )),
        "{denied}"
    );
    let saved = commit(
        &consumer["id"],
        json!([
            {"action":"update", "file_path":".gitlab-ci.yml", "content":invalid_request},
        ]),
    );
    let (status, body) = request(
        &base,
        &format!(
            "/api/v4{scope}/ci/lint?include_jobs=true&content_ref={}",
            saved["id"].as_str().unwrap()
        ),
        &["--header", &owner],
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["errors"],
        redacted_error
    );

    let public_id = &public_library["id"];
    let public_scope = format!("/projects/{public_id}");
    let public_config = format!("include: {{remote: '{remote}/public-local-header.yml'}}\n");
    let pinned = commit(
        public_id,
        json!([
            {"action":"create", "file_path":"header.yml", "content":"inputs:\n  mode: {default: pinned}\n"},
            {"action":"create", "file_path":".gitlab-ci.yml", "content":public_config},
        ]),
    );
    let pinned = pinned["id"].as_str().unwrap();
    post(
        &format!("{public_scope}/repository/branches"),
        &owner,
        json!({"branch":"held","ref":pinned}),
        201,
    );
    let moved = commit(
        public_id,
        json!([
            {"action":"update", "file_path":"header.yml", "content":"inputs:\n  mode: {default: moved}\n"},
        ]),
    );
    let moved = moved["id"].as_str().unwrap();
    for (query, expected_sha, script) in [
        (format!("content_ref={pinned}"), pinned, "echo pinned"),
        (
            format!("content_ref={pinned}&dry_run=true&dry_run_ref=held"),
            pinned,
            "echo pinned",
        ),
        ("content_ref=main".into(), moved, "echo moved"),
    ] {
        let (status, body) = request(
            &base,
            &format!("/api/v4{public_scope}/ci/lint?include_jobs=true&{query}"),
            &["--header", &owner],
        );
        assert_eq!(status, 200, "{body}");
        let result: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(result["valid"], true, "{}", result["errors"]);
        assert_eq!(result["jobs"][0]["script"], json!([script]));
        let local = &result["includes"][1];
        assert_eq!(local["type"], "local");
        assert_eq!(
            local["context_project"],
            public_library["path_with_namespace"]
        );
        assert_eq!(local["context_sha"], expected_sha);
        assert!(
            local["raw"]
                .as_str()
                .unwrap()
                .ends_with(&format!("/-/raw/{expected_sha}/header.yml"))
        );
    }
    transport.abort();
}
