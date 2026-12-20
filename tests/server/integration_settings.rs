use super::{
    Postgres,
    deploy_keys::{api, auth_for},
    integration_commands::{body, field, login},
    request, serve,
    webhook_queue::Receipt,
};
use serde_json::{Value, json};
use std::net::TcpListener;

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn integration_settings_require_a_browser_grant_and_never_copy_parent_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let db = Postgres::start(dir.path());
    let owner = auth_for(&db, "integration-owner");
    let editor = auth_for(&db, "integration-editor");
    let sink = TcpListener::bind("127.0.0.1:0").unwrap();
    sink.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", sink.local_addr().unwrap());
    let mut command = db.forge();
    command
        .env("FORGE_WEBHOOK_LOCAL_ORIGINS", &origin)
        .env_remove("FORGE_PUBLIC_URL");
    let (_app, base) = serve(command, dir.path());
    let jar = dir.path().join("editor.jar");
    let jar = jar.to_str().unwrap();
    login(&db, &base, "integration-editor", jar);
    let call =
        |method: &str, route: &str, data, status| api(&base, route, &owner, method, data, status);
    let user = api(&base, "/api/v4/user", &editor, "GET", None, 200);
    let group = call(
        "POST",
        "/api/v4/groups",
        Some(json!({"name":"triage","path":"triage","visibility":"private"})),
        201,
    );
    let project = call(
        "POST",
        "/api/v4/projects",
        Some(
            json!({"name":"site","namespace_id":group["id"],"visibility":"private","initialize_with_readme":true}),
        ),
        201,
    );
    let api_path = format!("/api/v4/projects/{}", project["id"]);
    let member = format!("{api_path}/members/{}", user["id"]);
    let index = "/triage/site/-/settings/integrations";
    let edit = format!("{index}/mattermost/edit");
    let redacted = |html: &str| {
        assert!(!html.contains("parent-private"));
        assert!(!html.contains("project-private"));
        assert!(!html.contains("synthetic-password"));
    };
    let fields = |page: &str| {
        let data = field(page, r#" data-fields=""#)
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&");
        serde_json::from_str::<Vec<Value>>(&data).unwrap()
    };
    let get = |url: &str, status| {
        let (code, page) = request(&base, url, &["--cookie", jar, "-H", "Accept: text/html"]);
        assert_eq!(code, status, "GET {url}");
        redacted(&page);
        page
    };
    get(index, 404);
    call(
        "POST",
        &format!("{api_path}/members"),
        Some(json!({"user_id":user["id"],"access_level":40})),
        201,
    );
    let page = get(index, 200);
    let specs: Value =
        serde_json::from_str(include_str!("../../src/v4/integrations/catalog.json")).unwrap();
    let mut count = 0;
    for (slug, spec) in specs.as_object().unwrap() {
        let path = format!("{index}/{}/edit", slug.replace('-', "_"));
        if matches!(slug.as_str(), "jira-cloud-app" | "gitlab-slack-application") {
            assert!(!page.contains(&path));
            get(&path, 404);
            continue;
        }
        count += 1;
        assert!(page.contains(&path), "{path}");
        let form = get(&path, 200);
        if slug == "zentao" {
            assert!(form.contains("managed by the group"));
        } else {
            assert!(form.contains("js-vue-integration-settings"), "{slug}");
            let inputs = fields(&form);
            for required in spec["required"].as_array().unwrap() {
                assert!(
                    inputs
                        .iter()
                        .any(|f| f["name"] == *required && f["required"] == true),
                    "{slug} {required}"
                );
            }
        }
    }
    assert_eq!(count, 43);
    call(
        "PUT",
        "/api/v4/groups/triage/integrations/mattermost",
        Some(json!({"webhook":format!("{origin}/parent-private")})),
        200,
    );
    let inherited = get(&edit, 200);
    assert!(inherited.contains("js-vue-default-integration-settings"));
    assert!(!field(&inherited, r#"data-inherit-from-id=""#).is_empty());
    let csrf = field(&inherited, r#"name="csrf-token" content=""#);
    let post = |slug: &str, source: &str, token: &str, params: &[(&str, &str)], status| {
        let mut values = vec![("authenticity_token", token)];
        values.extend_from_slice(params);
        let form = body(&values);
        let (code, html) = request(
            &base,
            &format!("{index}/{slug}"),
            &[
                "--cookie",
                jar,
                "-H",
                "Accept: text/html",
                "-H",
                &format!("Origin: {source}"),
                "--data-binary",
                &format!("@{}", form.path().display()),
            ],
        );
        assert_eq!(code, status, "POST {slug}");
        redacted(&html);
    };
    let channel = "integration[webhook]";
    let hook = format!("{origin}/project-private");
    let custom = [
        (channel, hook.as_str()),
        ("integration[username]", "<b>Label</b>"),
    ];
    post("mattermost", "https://other.invalid", csrf, &custom, 403);
    post("mattermost", &base, "invalid", &custom, 422);
    post("mattermost", &base, csrf, &[(channel, "")], 422);
    post("mattermost", &base, csrf, &custom, 302);
    let page = get(&edit, 200);
    let inputs = fields(&page);
    assert!(inputs.iter().any(|f| f["name"] == "webhook"
        && f["type"] == "password"
        && f["value"] == "************"));
    assert!(page.contains("&lt;b&gt;Label&lt;/b&gt;"));
    post(
        "mattermost",
        &base,
        csrf,
        &[
            (channel, ""),
            ("integration[push_events]", "0"),
            ("integration[push_events]", "1"),
        ],
        302,
    );
    let saved = || {
        call(
            "GET",
            &format!("{api_path}/integrations/mattermost"),
            None,
            200,
        )
    };
    assert_eq!(saved()["inherited"], false);
    assert_eq!(saved()["push_events"], true);
    call(
        "POST",
        &format!("{api_path}/repository/files/test"),
        Some(json!({"branch":"main","content":"test","commit_message":"Test"})),
        201,
    );
    Receipt::receive_at(&sink, "/project-private").respond("200 OK");
    post(
        "mattermost",
        &base,
        csrf,
        &[("integration[use_inherited_settings]", "1")],
        302,
    );
    assert_eq!(saved()["inherited"], true);
    post("mattermost", &base, csrf, &[("_method", "delete")], 302);
    assert_eq!(saved()["active"], false);
    let disabled = get(&edit, 200);
    assert!(disabled.contains("js-vue-default-integration-settings"));
    assert!(field(&disabled, r#"data-inherit-from-id=""#).is_empty());
    let jenkins = "integration[jenkins_url]";
    post(
        "jenkins",
        &base,
        csrf,
        &[
            (jenkins, &origin),
            ("integration[project_name]", "site"),
            ("integration[username]", "builder"),
            ("integration[password]", "synthetic-password"),
        ],
        302,
    );
    let page = get(&format!("{index}/jenkins/edit"), 200);
    assert!(page.contains("Recent events") && !page.contains(&origin));
    post(
        "jenkins",
        &base,
        csrf,
        &[
            (jenkins, &format!("{origin}/changed")),
            ("integration[project_name]", "site"),
        ],
        422,
    );
    call("PUT", &member, Some(json!({"access_level":30})), 200);
    get(&edit, 404);
    post("mattermost", &base, csrf, &custom, 404);
    assert_eq!(saved()["active"], false);
}
