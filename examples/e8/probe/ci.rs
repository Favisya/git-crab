use super::{Probe, empty, project_label};
use serde_json::Value;
use std::io::{Cursor, Read};

// The manifest hashes the producer's single output, independent of ZIP metadata.
pub(super) fn archived_artifact(body: &[u8]) -> Option<Vec<u8>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(body)).ok()?;
    if archive.len() != 1 {
        return None;
    }
    let file = archive.by_index(0).ok()?;
    let size = file.size();
    if file.name().ok()? != "assembled.bin" || size > 66_000 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(size + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 == size).then_some(bytes)
}

fn source_matches(row: &Value, push: Option<&Value>, replay: bool) -> bool {
    // The second warm pipeline of each standalone push workload is created by
    // Git, not the API. B must preserve A's push as well as recording its own.
    let Some(proof) = push else {
        return row["ref"] == "main" && row["source"] == "api";
    };
    let branch = match row["iid"].as_u64() {
        Some(2) => "e8-proof-a",
        Some(24) if replay => "e8-proof-b",
        _ => return row["ref"] == "main" && row["source"] == "api",
    };
    row["source"] == "push"
        && row["ref"] == branch
        && ((replay && row["iid"] == 2)
            || (proof["passed"] == true
                && proof["source"] == "push"
                && proof["deliveries"] == 1
                && proof["branch"] == branch
                && proof["iid"] == row["iid"]
                && proof["sha"] == row["sha"]))
}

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
            && source_matches(row, state["supplemental"].get("standalone_push"), replay)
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
    p.check_empty_lists(
        "owner",
        "/projects/:id",
        &format!("/projects/{ci}"),
        &[
            "deployments",
            "pipeline_schedules",
            "secure_files",
            "triggers",
            "variables",
            "job_token_scope/groups_allowlist",
        ],
    );
    p.check(
        "/projects/:id/job_token_scope",
        "owner",
        &format!("/projects/{ci}/job_token_scope"),
        |v| v["inbound_enabled"] == true && v["outbound_enabled"] == false,
    );
    p.check(
        "/projects/:id/job_token_scope/allowlist",
        "owner",
        &format!("/projects/{ci}/job_token_scope/allowlist"),
        |v| {
            v.as_array()
                .is_some_and(|rows| rows.len() == 1 && rows[0]["id"] == ci)
        },
    );
    p.check(
        "/projects/:id/ci/lint",
        "owner",
        &format!("/projects/{ci}/ci/lint?include_jobs=true"),
        |v| {
            v["valid"] == true
                && empty(&v["errors"])
                && v["jobs"].as_array().is_some_and(|jobs| {
                    jobs.len() == 2
                        && [("producer", "build"), ("consumer", "test")].iter().all(
                            |&(name, stage)| {
                                jobs.iter().any(|j| {
                                    j["name"] == name
                                        && j["stage"] == stage
                                        && j["allow_failure"] == false
                                })
                            },
                        )
                })
        },
    );
    p.check(
        "/projects/:id/pipelines/:pipeline_id/bridges",
        "owner",
        &format!("{base}/bridges"),
        empty,
    );
    p.check(
        "/projects/:id/pipelines/:pipeline_id/trigger_jobs",
        "owner",
        &format!("{base}/trigger_jobs"),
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
    let producer_for = |pipeline: &Value| {
        jobs.as_array()
            .and_then(|rows| {
                rows.iter()
                    .find(|j| j["pipeline"]["id"] == *pipeline && j["name"] == "producer")
            })
            .and_then(|j| j["id"].as_u64())
            .unwrap_or_default()
    };
    let producer = producer_for(&history[0]["id"]);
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
    let latest = producer_for(last);
    let assembled = |v: &Value| {
        latest > 0
            && v["size"] == 65_536 + last.to_string().len() + 42
            && v["sha256"] == state["pipelines"]["last_artifact_sha256"]
    };
    p.check(
        "/projects/:id/jobs/:job_id/artifacts/*artifact_path",
        "owner",
        &format!("/projects/{ci}/jobs/{latest}/artifacts/assembled.bin"),
        assembled,
    );
    p.check(
        "/projects/:id/jobs/artifacts/:ref_name/raw/*artifact_path",
        "owner",
        &format!("/projects/{ci}/jobs/artifacts/main/raw/assembled.bin?job=producer"),
        assembled,
    );
    p.check(
        "/projects/:id/jobs/artifacts/:ref_name/download",
        "owner",
        &format!("/projects/{ci}/jobs/artifacts/main/download?job=producer"),
        assembled,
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
    let files = p.check(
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
    let file = files[0]["id"].as_u64().unwrap_or_default();
    p.check(
        "/projects/:id/packages/:package_id/package_files/:package_file_id/download",
        "reporter",
        &format!("{path}/package_files/{file}/download"),
        |v| file > 0 && v["size"] == 65_536 && v["sha256"] == files[0]["file_sha256"],
    );
    p.check(
        "/projects/:id/packages/protection/rules",
        "owner",
        &format!("/projects/{registry}/packages/protection/rules"),
        empty,
    );
    p.check(
        "/projects/:id/registry/protection/tag/rules",
        "owner",
        &format!("/projects/{registry}/registry/protection/tag/rules"),
        empty,
    );
    let label = project_label(&state);
    let owner = p.creds["owner"]["username"].as_str().unwrap_or_default();
    let repository = format!("{owner}/{label}-registry");
    p.check(
        "/projects/:id/registry/repositories",
        "reporter",
        &format!("/projects/{registry}/registry/repositories"),
        |v| {
            v.as_array().is_some_and(|rows| {
                rows.len() == 1
                    && rows[0]["id"].as_u64().is_some_and(|id| id > 0)
                    && rows[0]["project_id"] == registry
                    && rows[0]["name"] == ""
                    && rows[0]["path"] == repository
            })
        },
    );
    // The registry has generic packages, no Python distributions. A private
    // project still needs to enforce access to its empty simple index.
    let heading = format!("Links for {label}-registry");
    p.check(
        "/projects/:id/packages/pypi/simple",
        "reporter",
        &format!("/projects/{registry}/packages/pypi/simple"),
        |v| {
            v.as_str().is_some_and(|html| {
                html.contains(&format!("<title>{heading}</title>"))
                    && html.contains(&format!("<h1>{heading}</h1>"))
                    && !html.contains("<a ")
            })
        },
    );
    super::nuget::run(p, registry, version);
}

#[test]
fn by_ref_download_requires_the_single_raw_output() {
    use super::response_body;
    use std::io::Write;
    let archive = |names: &[&str]| {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for &name in names {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"\xff\n").unwrap();
        }
        zip.finish().unwrap().into_inner()
    };
    let raw = "/projects/1/jobs/artifacts/main/raw/assembled.bin?job=producer";
    let path = "/projects/1/jobs/artifacts/main/download?job=producer";
    let output = response_body(raw, b"\xff\n");
    assert_eq!(output["size"], 2);
    assert_eq!(response_body(path, &archive(&["assembled.bin"])), output);
    assert!(response_body(path, &archive(&["wrong.bin"])).is_null());
    assert!(response_body(path, &archive(&["assembled.bin", "extra"])).is_null());
    assert!(response_body(path, b"\xff\n").is_null());
}

#[test]
fn replay_preserves_the_original_push_and_validates_the_new_delivery() {
    use serde_json::json;
    let mut row = json!({"iid":2,"ref":"e8-proof-a","source":"push","sha":"abc"});
    let mut proof = json!({"iid":24,"branch":"e8-proof-b","source":"push","sha":"abc",
        "passed":true,"deliveries":1});
    assert!(source_matches(&row, Some(&proof), true));
    assert!(!source_matches(&row, Some(&proof), false));
    assert!(!source_matches(&row, None, true));
    row["iid"] = json!(24);
    assert!(!source_matches(&row, Some(&proof), true));
    row["ref"] = json!("e8-proof-b");
    assert!(source_matches(&row, Some(&proof), true));
    proof["deliveries"] = json!(2);
    assert!(!source_matches(&row, Some(&proof), true));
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
