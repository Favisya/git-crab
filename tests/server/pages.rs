use super::{
    Postgres,
    deploy_keys::{api, auth_for},
    integration_commands::{body, field, login},
    request, serve, wait_for,
};
use serde_json::{Value, json};
use std::{fs, io::Write};

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn pages_publish_stop_restore_and_unpublish() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "publisher");
    let other = auth_for(&db, "other");
    let mut command = db.forge();
    command
        .env("FORGE_PAGES_LISTEN", "127.0.0.1:0")
        .env("FORGE_PAGES_URL", "http://pages.example.test")
        .env("FORGE_PAGES_EXTERNAL_HTTPS", "true")
        .env_remove("FORGE_PUBLIC_URL");
    let (_app, base) = serve(command, root.path());
    let log = fs::read_to_string(root.path().join("app.log")).unwrap();
    let listener = format!(
        "http://{}",
        log.lines()
            .find_map(|s| s.strip_prefix("Pages listening on "))
            .unwrap()
    );
    let call = |method: &str, path: &str, payload: Option<Value>, status| {
        api(
            &base,
            &format!("/api/v4{path}"),
            &owner,
            method,
            payload,
            status,
        )
    };
    let project = call(
        "POST",
        "/projects",
        Some(
            json!({"name":"site","visibility":"private","default_branch":"main","initialize_with_readme":true}),
        ),
        201,
    );
    let id = project["id"].as_i64().unwrap();
    let scope = format!("/projects/{id}");
    let pages = format!("{scope}/pages");
    assert_eq!(project["pages_access_level"], "private");
    api(&base, &format!("/api/v4{pages}"), &other, "GET", None, 404);
    let opts = call(
        "PATCH",
        &pages,
        Some(json!({"pages_unique_domain_enabled":false})),
        200,
    );
    assert_eq!(opts["url"], "http://publisher.pages.example.test/site");
    assert_eq!(opts["deployments"], json!([]));
    let yaml = r#"create-pages:
  tags: [pages]
  script: echo synthetic
  pages:
    publish: dist/site
  artifacts:
    paths: [other.txt]
"#;
    call(
        "POST",
        &format!("{scope}/repository/commits"),
        Some(
            json!({"branch":"main","commit_message":"site [skip ci]","actions":[{"action":"create","file_path":".gitlab-ci.yml","content":yaml}]}),
        ),
        201,
    );
    call(
        "POST",
        &format!("{scope}/pipeline"),
        Some(json!({"ref":"main"})),
        201,
    );
    let runner = call(
        "POST",
        "/user/runners",
        Some(
            json!({"runner_type":"project_type","project_id":id,"tag_list":["pages"],"run_untagged":false}),
        ),
        201,
    );
    let send = |method: &str, path: &str, data: Value, status| {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        write!(file, "{data}").unwrap();
        let (actual, response) = request(
            &base,
            &format!("/api/v4{path}"),
            &[
                "-X",
                method,
                "--json",
                &format!("@{}", file.path().display()),
            ],
        );
        assert_eq!(actual, status, "{method} {path}");
        response
    };
    let job:Value=serde_json::from_str(&send("POST","/jobs/request",json!({"token":runner["token"],"system_id":"s_pages_fixture","info":{"name":"gitlab-runner","version":"19.6.0","platform":"linux","architecture":"amd64"}}),201)).unwrap();
    assert_eq!(
        job["artifacts"][0]["paths"],
        json!(["other.txt", "dist/site"])
    );
    assert!(
        job["variables"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["key"] == "CI_PAGES_URL" && v["value"] == opts["url"])
    );
    let path = root.path().join("site.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    for name in ["other.txt", "dist/site/index.html", "dist/site/404.html"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(name.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let mut headers = tempfile::NamedTempFile::new().unwrap();
    writeln!(headers, "JOB-TOKEN: {}", job["token"].as_str().unwrap()).unwrap();
    let job_path = format!("/jobs/{}", job["id"]);
    let upload = request(
        &base,
        &format!("/api/v4{job_path}/artifacts?artifact_type=archive&artifact_format=zip"),
        &[
            "-H",
            &format!("@{}", headers.path().display()),
            "--form",
            &format!("file=@{}", path.display()),
        ],
    );
    assert_eq!(upload.0, 201);
    send(
        "PUT",
        &job_path,
        json!({"token":job["token"],"state":"success"}),
        200,
    );
    wait_for(8, "Pages deployment", || {
        let state = call("GET", &pages, None, 200);
        (state["deployments"][0]["root_directory"] == "dist/site").then_some(())
    });
    let visit = |path: &str| {
        request(
            &listener,
            path,
            &["-H", "Host: publisher.pages.example.test"],
        )
    };
    assert_eq!(visit("/site/").0, 302);
    call(
        "PUT",
        &scope,
        Some(json!({"pages_access_level":"public"})),
        200,
    );
    assert_eq!(visit("/site/"), (200, "dist/site/index.html".into()));
    assert_eq!(visit("/site/other.txt"), (404, "dist/site/404.html".into()));
    assert_eq!(
        request(
            &listener,
            "/site/",
            &["-H", "Host: other.pages.example.test"]
        )
        .0,
        404
    );
    let graph = |auth: &tempfile::NamedTempFile, query: &str, variables: Value| {
        api(
            &base,
            "/api/graphql",
            auth,
            "POST",
            Some(json!({"query":query,"variables":variables})),
            200,
        )
    };
    let list = graph(
        &owner,
        r#"{project(fullPath:"publisher/site"){pagesForceHttps pagesUseUniqueDomain pagesDeployments(first:1,active:true,versioned:false,sort:CREATED_DESC){count nodes{id active ciBuildId fileCount rootDirectory url}}}}"#,
        json!({}),
    );
    let project = &list["data"]["project"];
    assert_eq!(project["pagesForceHttps"], false, "{list}");
    assert_eq!(project["pagesUseUniqueDomain"], false);
    assert_eq!(project["pagesDeployments"]["count"], 1);
    let node = &project["pagesDeployments"]["nodes"][0];
    assert_eq!(node["url"], opts["url"]);
    assert_eq!(node["rootDirectory"], "dist/site");
    assert_eq!(node["fileCount"], 5);
    assert_eq!(node["ciBuildId"], job["id"].to_string());
    let variables = json!({"input":{"id":node["id"],"clientMutationId":"probe"}});
    let stop = "mutation($input:DeletePagesDeploymentInput!){deletePagesDeployment(input:$input){errors clientMutationId pagesDeployment{active deletedAt}}}";
    assert!(graph(&other, stop, variables.clone())["errors"].is_array());
    assert_eq!(visit("/site/").0, 200);
    let deleted = graph(&owner, stop, variables.clone());
    let result = &deleted["data"]["deletePagesDeployment"];
    assert_eq!(result["pagesDeployment"]["active"], false, "{deleted}");
    assert!(result["pagesDeployment"]["deletedAt"].is_string());
    assert_eq!(result["clientMutationId"], "probe");
    assert_eq!(visit("/site/").0, 404);
    let restore = "mutation($input:RestorePagesDeploymentInput!){restorePagesDeployment(input:$input){errors pagesDeployment{active deletedAt}}}";
    assert_eq!(
        graph(&owner, restore, variables)["data"]["restorePagesDeployment"]["pagesDeployment"],
        json!({"active":true,"deletedAt":null})
    );
    assert_eq!(visit("/site/").0, 200);
    call("PATCH", &pages, Some(json!({"pages_https_only":true})), 200);
    assert_eq!(visit("/site/").0, 302);
    assert_eq!(
        request(
            &listener,
            "/site/",
            &[
                "-H",
                "Host: publisher.pages.example.test",
                "-H",
                "X-Forwarded-Proto: https"
            ]
        )
        .0,
        200
    );
    call(
        "PATCH",
        &pages,
        Some(json!({"pages_https_only":false})),
        200,
    );
    let path = "/publisher/site/-/pages";
    let jar = root.path().join("login.jar");
    let jar = jar.to_str().unwrap();
    login(&db, &base, "publisher", jar);
    let ui = || request(&base, path, &["--cookie", jar, "-H", "Accept: text/html"]);
    let (status, page) = ui();
    assert_eq!(status, 200);
    assert!(page.contains(r#"id="js-pages" data-full-path="publisher/site""#));
    assert!(page.contains(r#"data-page="projects:pages:show""#));
    assert!(page.contains(r#"aria-controls="domains-settings""#));
    let csrf = field(&page, r#"name="authenticity_token" value=""#);
    let deployment = node["id"].as_str().unwrap().rsplit('/').next().unwrap();
    let action = |verb, token| {
        let file = body(&[
            ("authenticity_token", token),
            ("deployment", deployment),
            ("action", verb),
        ]);
        request(
            &base,
            path,
            &[
                "--cookie",
                jar,
                "-H",
                &format!("Origin: {base}"),
                "--data-binary",
                &format!("@{}", file.path().display()),
            ],
        )
        .0
    };
    assert_eq!(action("stop", "invalid"), 422);
    assert_eq!(action("stop", csrf), 303);
    assert_eq!(visit("/site/").0, 404);
    assert_eq!(action("restore", csrf), 303);
    assert_eq!(visit("/site/").0, 200);
    call("DELETE", &pages, None, 204);
    assert_eq!(visit("/site/").0, 404);
    assert_eq!(action("restore", csrf), 404);
}
