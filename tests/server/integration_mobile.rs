use super::{
    Postgres,
    deploy_keys::{api, auth_for},
    request, serve,
};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair},
};
use serde_json::{Value, json};
use std::fs;
use x509_cert::der::{SecretDocument, pem::LineEnding};

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn mobile_credentials_require_an_eligible_ref_at_creation_and_at_assignment() {
    let dir = tempfile::tempdir().unwrap();
    let db = Postgres::start(dir.path());
    let owner = auth_for(&db, "mobile-admin");
    let (_app, base) = serve(db.forge(), dir.path());
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"mobile","visibility":"private","initialize_with_readme":true})),
        201,
    );
    let path = format!("/api/v4/projects/{}", project["id"]);
    let post = |suffix: &str, body: Value| {
        api(
            &base,
            &format!("{path}/{suffix}"),
            &owner,
            "POST",
            Some(body),
            201,
        )
    };

    let apple = format!("{path}/integrations/apple-app-store");
    let google = format!("{path}/integrations/google-play");
    let der = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &SystemRandom::new())
        .unwrap();
    let pem = SecretDocument::try_from(der.as_ref())
        .unwrap()
        .to_pem("PRIVATE KEY", LineEnding::LF)
        .unwrap();
    let account = json!({
        "type":"service_account","project_id":"ci","private_key":"test-key","private_key_id":"test-id",
        "client_email":"ci@example.test","client_id":"test-client","auth_uri":"test",
        "token_uri":"test","auth_provider_x509_cert_url":"test","client_x509_cert_url":"test"
    }).to_string();
    let apple_settings = json!({"app_store_issuer_id":"ab123456-0000-0000-0000-000000000000",
        "app_store_key_id":"TEST1","app_store_private_key":pem.as_str(),"app_store_private_key_file_name":"AuthKey.p8"});
    let mut google_settings = json!({"package_name":"com.example.test","service_account_key":account,"service_account_key_file_name":"credentials.json"});

    let put = |route: &str, body: &Value, status: u16| {
        let file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        fs::write(file.path(), body.to_string()).unwrap();
        let (code, reply) = request(
            &base,
            route,
            &[
                "-X",
                "PUT",
                "-H",
                &format!("@{}", owner.path().display()),
                "--json",
                &format!("@{}", file.path().display()),
            ],
        );
        assert_eq!(code, status);
        for value in [
            reply,
            api(&base, route, &owner, "GET", None, 200).to_string(),
        ] {
            assert!(!value.contains("BEGIN PRIVATE KEY") && !value.contains("test-key"));
            let json: Value = serde_json::from_str(&value).unwrap();
            assert!(json["properties"].get("app_store_private_key").is_none());
            assert!(json["properties"].get("service_account_key").is_none());
        }
    };
    put(&apple, &apple_settings, 200);
    put(&google, &google_settings, 200);
    let mut invalid = google_settings.clone();
    invalid["service_account_key"] = json!("{");
    put(&google, &invalid, 400);
    post(
        "repository/files/.gitlab-ci.yml",
        json!({
            "branch":"mobile","start_branch":"main",
            "content":"release:\n  tags: [mobile]\n  script: echo ready\n",
            "commit_message":"Configure releases [skip ci]"
        }),
    );
    let runner = api(
        &base,
        "/api/v4/user/runners",
        &owner,
        "POST",
        Some(
            json!({"runner_type":"project_type","project_id":project["id"],"tag_list":["mobile"],"run_untagged":false}),
        ),
        201,
    );
    let body = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    let payload = json!({"token":runner["token"],"system_id":"s_abcdef123456","info":{"name":"gitlab-runner","version":"19.6.0","platform":"linux","architecture":"amd64"}});
    fs::write(body.path(), payload.to_string()).unwrap();
    let queue = || post("pipeline", json!({"ref":"mobile"}));
    let claim = || {
        let (status, response) = request(
            &base,
            "/api/v4/jobs/request",
            &["--json", &format!("@{}", body.path().display())],
        );
        assert_eq!(status, 201);
        let job: Value = serde_json::from_str(&response).unwrap();
        job["variables"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| {
                let key = v["key"].as_str().unwrap();
                key.starts_with("SUPPLY_") || key.starts_with("APP_STORE_CONNECT_API_KEY_")
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    queue();
    post(
        "protected_branches",
        json!({"name":"mobile","push_access_level":40,"merge_access_level":40}),
    );
    assert!(claim().is_empty());

    queue();
    let vars = claim();
    assert_eq!(vars.len(), 6);
    assert!(vars.iter().all(|v| v["public"] == false));
    assert_eq!(vars.iter().filter(|v| v["masked"] == true).count(), 4);
    assert!(
        vars.iter()
            .any(|v| v["key"] == "SUPPLY_JSON_KEY_DATA" && v["value"] == account)
    );

    queue();
    api(
        &base,
        &format!("{path}/protected_branches/mobile"),
        &owner,
        "DELETE",
        None,
        204,
    );
    assert!(claim().is_empty());

    google_settings["google_play_protected_refs"] = json!(false);
    put(&google, &google_settings, 200);
    queue();
    assert_eq!(claim().len(), 2);
    queue();
    api(&base, &google, &owner, "DELETE", None, 204);
    assert!(claim().is_empty());
}
