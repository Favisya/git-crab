use super::{Postgres, checked, request, serve};
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use std::{fs, io::Write};

#[test]
#[ignore = "requires local PostgreSQL executables and curl"]
fn dotenv_is_transferred_only_to_selected_same_pipeline_jobs() {
    let root = tempfile::Builder::new()
        .prefix("forge-dotenv-")
        .tempdir()
        .unwrap();
    let postgres = Postgres::start(root.path());
    let header = |name: &str, value: &str| {
        let path = root.path().join(name);
        fs::write(&path, value).unwrap();
        format!("@{}", path.display())
    };
    let token =
        String::from_utf8(checked(postgres.forge().args(["create-user", "owner"]))).unwrap();
    let owner = header("owner", &format!("PRIVATE-TOKEN: {}\n", token.trim()));
    let (_app, base) = serve(postgres.forge(), root.path());
    let body_path = root.path().join("request.json");
    let body = format!("@{}", body_path.display());
    let api = |method: &str, path: &str, data: Option<Value>, expected| -> Value {
        let mut options = vec!["--request", method, "--header", &owner];
        if let Some(data) = data {
            fs::write(&body_path, data.to_string()).unwrap();
            options.extend(["--json", &body]);
        }
        let (status, response) = request(&base, &format!("/api/v4{path}"), &options);
        assert_eq!(status, expected, "{method} {path}");
        if response.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&response).unwrap()
        }
    };
    let project = api(
        "POST",
        "/projects",
        Some(json!({
            "name":"dotenv", "visibility":"private", "default_branch":"main", "initialize_with_readme":true,
        })),
        201,
    );
    let project_id = project["id"].as_i64().unwrap();
    let scope = format!("/projects/{project_id}");
    api(
        "POST",
        &format!("{scope}/variables"),
        Some(json!({
            "key":"PRECEDENCE","value":"project","protected":false,
        })),
        201,
    );
    let config = r#"
default:
  tags: [dotenv]
produce:
  stage: build
  allow_failure: true
  script: echo ready
  artifacts:
    access: none
    expire_in: 5 minutes
    reports:
      dotenv: report.env
consume:
  script: echo consume
  dependencies: [produce]
  variables:
    INHERITED: yaml
isolated:
  script: echo isolated
  needs: [{job: produce, artifacts: false}]
"#;
    api(
        "POST",
        &format!("{scope}/repository/commits"),
        Some(json!({
            "branch":"main", "commit_message":"CI dotenv fixture [skip ci]", "actions":[
                {"action":"create","file_path":".gitlab-ci.yml","content":config}
            ],
        })),
        201,
    );
    api(
        "POST",
        &format!("{scope}/pipeline"),
        Some(json!({"ref":"main"})),
        201,
    );
    let runner = api(
        "POST",
        "/user/runners",
        Some(json!({
            "runner_type":"project_type","project_id":project_id,"tag_list":["dotenv"],"run_untagged":false,
        })),
        201,
    );
    let claim = || {
        api(
            "POST",
            "/jobs/request",
            Some(json!({
                "token":runner["token"],"system_id":"s_dotenv_fixture",
                "info":{"name":"gitlab-runner","version":"19.6.0","platform":"linux","architecture":"amd64"},
            })),
            201,
        )
    };
    let finish = |job: &Value, state| {
        api(
            "PUT",
            &format!("/jobs/{}", job["id"]),
            Some(json!({
                "token":job["token"],"state":state,
            })),
            200,
        );
    };
    let producer = claim();
    assert_eq!(producer["job_info"]["name"], "produce");
    assert_eq!(
        producer["artifacts"],
        json!([{
            "name":".env","paths":["report.env"],"when":"always",
            "artifact_type":"dotenv","artifact_format":"gzip","expire_in":"5 minutes",
        }])
    );
    let producer_id = producer["id"].as_i64().unwrap();
    let auth = header(
        "job-header",
        &format!("JOB-TOKEN: {}\n", producer["token"].as_str().unwrap()),
    );
    let report_path = root.path().join(".env.gz");
    let file = format!("file=@{}", report_path.display());
    let upload = |format, expected| {
        let (status, _) = request(
            &base,
            &format!(
                "/api/v4/jobs/{producer_id}/artifacts?artifact_type=dotenv&artifact_format={format}"
            ),
            &["--header", &auth, "--form", &file],
        );
        assert_eq!(status, expected);
    };
    fs::write(&report_path, b"not a gzip report").unwrap();
    upload("raw", 400);
    upload("gzip", 400);
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(b"INHERITED=first\nINHERITED=dotenv\nPRECEDENCE=dotenv\nONLY_REPORT=present\n")
        .unwrap();
    let gzip = gzip.finish().unwrap();
    fs::write(&report_path, &gzip).unwrap();
    upload("gzip", 201);
    upload("gzip", 201);
    finish(&producer, "failed");

    let producer_path = format!("{scope}/jobs/{producer_id}");
    let details = api("GET", &producer_path, None, 200);
    assert_eq!(
        details["artifacts"],
        json!([{
            "file_type":"dotenv","file_format":"gzip","filename":".env.gz","size":gzip.len(),
        }])
    );
    assert!(details["artifacts_expire_at"].is_string());
    let artifacts = format!("{producer_path}/artifacts");
    api("GET", &format!("{artifacts}?file_type=dotenv"), None, 403);
    let jobs = [claim(), claim()];
    let find = |name| {
        jobs.iter()
            .find(|job| job["job_info"]["name"] == name)
            .unwrap()
    };
    let consume = find("consume");
    let isolated = find("isolated");
    assert_eq!(consume["dependencies"], json!([]));
    assert_eq!(value(consume, "INHERITED"), Some("dotenv"));
    assert_eq!(value(consume, "PRECEDENCE"), Some("project"));
    assert_eq!(value(consume, "ONLY_REPORT"), Some("present"));
    assert_eq!(value(isolated, "ONLY_REPORT"), None);
    finish(consume, "success");
    finish(isolated, "success");

    api("DELETE", &artifacts, None, 204);
    api("GET", &format!("{artifacts}?file_type=dotenv"), None, 404);
    let retry = api(
        "POST",
        &format!("{scope}/jobs/{}/retry", consume["id"]),
        None,
        201,
    );
    let job = claim();
    assert_eq!(retry["id"], job["id"]);
    assert_eq!(value(&job, "INHERITED"), Some("yaml"));
    assert_eq!(value(&job, "ONLY_REPORT"), None);
}

fn value<'a>(job: &'a Value, key: &str) -> Option<&'a str> {
    let variable = job["variables"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|field| field["key"] == key)?;
    variable["value"].as_str()
}
