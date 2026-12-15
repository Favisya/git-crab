use super::Probe;
use serde_json::Value;

fn jobs_match(jobs: &Value, history: &Value, sha: &Value) -> bool {
    let (Some(jobs), Some(history)) = (jobs.as_array(), history.as_array()) else {
        return false;
    };
    let mut ids = std::collections::BTreeSet::new();
    let mut stages = std::collections::BTreeSet::new();
    for job in jobs {
        let Some(id) = job["id"].as_u64() else {
            return false;
        };
        if id == 0 || !ids.insert(id) || job["status"] != "success" || &job["commit"]["id"] != sha {
            return false;
        }
        stages.insert((
            job["pipeline"]["id"].as_u64(),
            job["name"].as_str(),
            job["stage"].as_str(),
        ));
    }
    jobs.len() == history.len() * 2
        && history.iter().all(|row| {
            let id = row["id"].as_u64();
            stages.contains(&(id, Some("producer"), Some("build")))
                && stages.contains(&(id, Some("consumer"), Some("test")))
        })
}

pub(super) fn run(p: &mut Probe) {
    let ci = p.id("ci");
    let state = p.state.clone();
    let sha = &state["ci"]["sha"];
    let last = &state["pipelines"]["last"];
    let replay = state["events"] == 88;
    let count = if replay { 44 } else { 22 };
    let pipeline = |row: &Value| {
        row["project_id"] == ci
            && row["sha"] == *sha
            && row["ref"] == "main"
            && row["source"] == "api"
            && row["status"] == "success"
    };
    let history = p.check(
        "/projects/:id/pipelines",
        "owner",
        &format!("/projects/{ci}/pipelines?order_by=id&sort=asc&per_page=100"),
        |v| {
            v.as_array().is_some_and(|rows| {
                rows.len() == count
                    && rows
                        .windows(2)
                        .all(|pair| pair[0]["id"].as_u64() < pair[1]["id"].as_u64())
                    && rows[0]["id"].as_u64().is_some_and(|id| id > 0)
                    && rows[count - 22]["id"] == state["pipelines"]["first"]
                    && rows[count - 1]["id"] == *last
                    && rows
                        .iter()
                        .enumerate()
                        .all(|(i, row)| row["iid"] == i + 1 && pipeline(row))
            })
        },
    );
    p.check(
        "/projects/:id/pipelines/latest",
        "owner",
        &format!("/projects/{ci}/pipelines/latest?ref=main"),
        |v| v["id"] == *last && v["iid"] == count && pipeline(v),
    );

    // In B, probe the oldest imported pipeline as well as the new head.
    let first = history[0]["id"].as_u64().unwrap_or_default();
    let base = format!("/projects/{ci}/pipelines/{first}");
    let empty = |v: &Value| v.as_array().is_some_and(Vec::is_empty);
    p.check(
        "/projects/:id/pipelines/:pipeline_id/bridges",
        "owner",
        &format!("{base}/bridges"),
        empty,
    );
    p.check(
        "/projects/:id/pipelines/:pipeline_id/variables",
        "owner",
        &format!("{base}/variables"),
        empty,
    );
    p.check(
        "/projects/:id/pipelines/:pipeline_id/test_report",
        "owner",
        &format!("{base}/test_report"),
        |v| v["total_count"] == 0 && empty(&v["test_suites"]),
    );
    p.check(
        "/projects/:id/pipelines/:pipeline_id/test_report_summary",
        "owner",
        &format!("{base}/test_report_summary"),
        |v| v["total"]["count"] == 0 && empty(&v["test_suites"]),
    );

    let jobs = p.check(
        "/projects/:id/jobs",
        "owner",
        &format!("/projects/{ci}/jobs?per_page=100"),
        |v| jobs_match(v, &history, sha),
    );
    let producer = jobs
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|j| j["pipeline"]["id"] == first && j["name"] == "producer")
        })
        .and_then(|j| j["id"].as_u64())
        .unwrap_or_default();
    p.check(
        "/projects/:id/jobs/:job_id",
        "owner",
        &format!("/projects/{ci}/jobs/{producer}"),
        |v| {
            v["id"] == producer
                && v["pipeline"]["id"] == first
                && v["commit"]["id"] == *sha
                && v["name"] == "producer"
                && v["status"] == "success"
                && v["artifacts_file"]["size"].as_u64().is_some_and(|n| n > 0)
        },
    );
    // The producer appends "<pipeline ID>-<commit SHA>\n" to the 64 KiB fixture.
    let bytes = 65_536 + first.to_string().len() + 42;
    p.check(
        "/projects/:id/jobs/:job_id/artifacts/tree",
        "owner",
        &format!("/projects/{ci}/jobs/{producer}/artifacts/tree"),
        |v| {
            v.as_array().is_some_and(|rows| rows.len() == 1)
                && v[0]["path"] == "assembled.bin"
                && v[0]["type"] == "file"
                && v[0]["size"] == bytes
        },
    );

    let git = p.id("git");
    p.check(
        "/projects/:id/environments",
        "reporter",
        &format!("/projects/{git}/environments"),
        |v| {
            v.as_array().is_some_and(|rows| {
                rows.len() == if replay { 2 } else { 1 }
                    && rows.iter().all(|r| r["state"] == "available")
                    && rows.iter().any(|r| r["name"] == "staging")
                    && (!replay || rows.iter().any(|r| r["name"] == "staging-b"))
            })
        },
    );

    let registry = p.id("registry");
    let version = if replay { "4.0.100" } else { "1.0.100" };
    let package = |v: &Value| {
        v["name"] == "demo"
            && v["package_type"] == "generic"
            && state["registry"]["tag"] == version
            && v["version"] == version
            && v["status"] == "default"
    };
    let packages = p.check(
        "/projects/:id/packages",
        "reporter",
        &format!("/projects/{registry}/packages?package_type=generic&package_name=demo&package_version={version}"),
        |v| v.as_array().is_some_and(|rows| rows.len() == 1 && package(&rows[0])),
    );
    let id = packages[0]["id"].as_u64().unwrap_or_default();
    let path = format!("/projects/{registry}/packages/{id}");
    p.check(
        "/projects/:id/packages/:package_id",
        "reporter",
        &path,
        |v| v["id"] == id && package(v),
    );
    p.check(
        "/projects/:id/packages/:package_id/package_files",
        "reporter",
        &format!("{path}/package_files"),
        |v| {
            v.as_array().is_some_and(|rows| rows.len() == 1)
                && v[0]["file_name"] == "payload.bin"
                && v[0]["size"] == 65_536
                && v[0]["file_sha256"]
                    .as_str()
                    .is_some_and(|hash| state["registry"]["file"] == format!("sha256:{hash}"))
        },
    );
}

#[test]
fn pipeline_jobs_keep_their_ids_and_relationships() {
    use serde_json::json;
    let history = json!([{"id": 27}]);
    let mut jobs = json!([
        {"id": 58, "status": "success", "commit":{"id":"abc"}, "pipeline":{"id":27},
          "name":"consumer", "stage":"test"},
        {"id": 57, "status": "success", "commit":{"id":"abc"}, "pipeline":{"id":27},
          "name":"producer", "stage":"build"}
    ]);
    let sha = json!("abc");
    assert!(jobs_match(&jobs, &history, &sha));
    assert!(!jobs_match(&jobs, &json!([{"id": 26}]), &sha));
    jobs[0]["id"] = json!(57);
    assert!(!jobs_match(&jobs, &history, &sha));
}
