use super::{Postgres, checked, request, serve};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn rejects_unsupported_ce_merge_requirement_before_importing_settings() {
    let root = tempfile::Builder::new()
        .prefix("forge-merge-settings-")
        .tempdir()
        .unwrap();
    let db = Postgres::start(root.path());
    let token = String::from_utf8(checked(db.forge().args(["create-user", "owner"]))).unwrap();
    let header = root.path().join("owner-header");
    let basic = STANDARD.encode(format!("owner:{}", token.trim()));
    fs::write(&header, format!("Authorization: Basic {basic}\n")).unwrap();
    let header = format!("@{}", header.display());
    let (_app, base) = serve(db.forge(), root.path());
    let (status, body) = request(
        &base,
        "/api/v4/projects",
        &[
            "--header",
            &header,
            "--json",
            r#"{"name":"archive","initialize_with_readme":true,"squash_option":"always","only_allow_merge_if_all_discussions_are_resolved":true}"#,
        ],
    );
    assert_eq!(status, 201, "{body}");

    let current = || {
        let (status, body) = request(
            &base,
            "/api/v4/projects/owner%2Farchive",
            &["--header", &header],
        );
        assert_eq!(status, 200, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let source_file = root.path().join("project.json");
    let repos = root.path().join("repos");
    let import = || {
        let mut command = db.forge();
        command
            .args([
                "import-merge-settings",
                "--owner",
                "owner",
                "--name",
                "archive",
                "--source-project",
                "20",
                "--source",
            ])
            .arg(&source_file)
            .arg("--repos")
            .arg(&repos);
        command
    };
    // Stock CE omits the project ID and serializes the merge method via the legacy flags.
    let archive = json!({
        "merge_requests_ff_only_enabled": false, "merge_requests_rebase_enabled": false,
        "squash_option": "default_off", "only_allow_merge_if_all_discussions_are_resolved": false,
        "only_allow_merge_if_pipeline_succeeds": false
    });
    let api = json!({
        "id": 20, "merge_method": "merge", "squash_option": "default_off",
        "only_allow_merge_if_all_discussions_are_resolved": false
    });
    let receipt = || {
        checked(Command::new("psql").args([
            "-XAtq",
            "-v",
            "ON_ERROR_STOP=1",
            db.dsn.as_str(),
            "-c",
            "SELECT row_to_json(r) FROM gitlab_project_merge_settings r",
        ]))
    };
    let reject = |mut source: Value, expected: &Value| {
        source["only_allow_merge_if_pipeline_succeeds"] = json!(true);
        fs::write(&source_file, source.to_string()).unwrap();
        for options in [None, Some("--dry-run")] {
            let failed = import().args(options).output().unwrap();
            assert!(!failed.status.success());
            assert!(String::from_utf8_lossy(&failed.stderr).contains(
                "unsupported source merge requirement only_allow_merge_if_pipeline_succeeds"
            ));
            assert_eq!(&current(), expected);
        }
    };
    let before = current();
    reject(archive.clone(), &before);
    reject(api.clone(), &before);
    assert!(receipt().is_empty());

    fs::write(&source_file, archive.to_string()).unwrap();
    checked(&mut import());
    let after = current();
    assert_eq!(after["merge_method"], "merge");
    assert_eq!(after["squash_option"], "default_off");
    assert_eq!(
        after["only_allow_merge_if_all_discussions_are_resolved"],
        false
    );
    let saved_receipt = receipt();
    assert!(!saved_receipt.is_empty());

    fs::write(&source_file, api.to_string()).unwrap();
    assert!(String::from_utf8_lossy(&checked(&mut import())).contains("Previously imported"));
    assert_eq!(current(), after);
    reject(api, &after);
    assert_eq!(receipt(), saved_receipt);
}
