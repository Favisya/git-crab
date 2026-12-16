//! Recompute the E8 verdict from the paired client rows and transfer evidence.
#[path = "e7/report.rs"]
#[allow(dead_code)] // E7 also has a file-based CLI for the original endpoint switch.
mod e7;
#[path = "e8/inventory.rs"]
mod inventory;
#[path = "e8/probe/mod.rs"]
mod probe;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{env, fs, process::ExitCode};

const SIDES: [&str; 2] = ["ce", "forge"];
const WINDOWS: [&str; 2] = ["idle", "load"];
const RESOURCES: [&str; 7] = [
    "cpu_ms",
    "mean_pss_bytes",
    "peak_pss_bytes",
    "disk_read_bytes",
    "disk_write_bytes",
    "tcp_rx_bytes",
    "tcp_tx_bytes",
];

fn measured(row: &Value) -> bool {
    row["ok"] == true && row["timeout"] != true && row["ms"].as_f64().is_some_and(|ms| ms > 0.)
}

// A partially successful series has no comparable throughput. Keep its failure counts.
fn stage(raw: &Value, phase: &str, label: &str, failures: &mut Vec<String>) -> Value {
    let rows = raw.as_array().map_or(&[][..], Vec::as_slice);
    let mut stats = json!({});
    let mut seen = 0;
    for &(_, ops, warm, load) in e7::WORKLOADS {
        let expected = if phase == "load" { load } else { warm };
        for &op in ops {
            let series: Vec<_> = rows.iter().filter(|v| v["op"] == op).cloned().collect();
            let n = series.len();
            seen += n;
            let errors = series.iter().filter(|r| !measured(r)).count();
            let timeouts = series.iter().filter(|r| r["timeout"] == true).count();
            let metrics = || -> Result<Value> {
                ensure!(
                    n == expected && errors == 0,
                    "expected {expected}, got {n} with {errors} errors"
                );
                let mut m = e7::metrics(&series, op)?;
                ensure!(e7::number(&m, "ops_per_second")? > 0.);
                m["timeouts"] = json!(timeouts);
                Ok(m)
            };
            stats[op] = metrics().unwrap_or_else(|e| {
                failures.push(format!("{label}.{phase}.{op}: {e}"));
                json!({"n":n,"errors":errors,"timeouts":timeouts,"valid":false})
            });
        }
    }
    if rows.len() != seen {
        failures.push(format!("{label}.{phase}: unknown operation"));
    }
    stats
}

fn registry_skew(raw: &Value) -> Result<Value> {
    let rows = |side: &str| -> Result<Vec<&Value>> {
        Ok(raw[side]["load"]
            .as_array()
            .context("missing load")?
            .iter()
            .filter(|r| {
                r["op"]
                    .as_str()
                    .is_some_and(|op| op.starts_with("registry."))
            })
            .collect())
    };
    let (a, b) = (rows("ce")?, rows("forge")?);
    ensure!(
        !a.is_empty() && a.len() == b.len(),
        "unpaired registry samples"
    );
    let mut skew = vec![];
    for (x, y) in a.into_iter().zip(b) {
        ensure!(
            x["op"] == y["op"] && x["bytes"] == y["bytes"] && x["bytes"].as_u64().unwrap_or(0) > 0,
            "registry order or payload size differs"
        );
        skew.push((e7::number(x, "start_us")? - e7::number(y, "start_us")?).abs() / 1000.);
    }
    Ok(e7::percentiles(&mut skew))
}

fn resources(data: &mut Value) -> Result<Vec<String>> {
    ensure!(data.is_object(), "missing resource windows");
    let mut misses = vec![];
    for window in WINDOWS {
        let pair = &mut data[window];
        let elapsed = e7::number(&pair["ce"], "elapsed_ms")?;
        ensure!(
            elapsed >= 60_000.
                && e7::number(&pair["forge"], "elapsed_ms")? >= 60_000.
                && (elapsed - e7::number(&pair["forge"], "elapsed_ms")?).abs() < 100.,
            "{window} has inconsistent measurement windows"
        );
        for side in SIDES {
            ensure!(pair[side].is_object(), "missing {window}.{side}");
            let row = &mut pair[side];
            let services: &[&str] = if side == "ce" {
                &[
                    "ce-postgresql",
                    "ce-gitaly",
                    "ce-puma",
                    "ce-sidekiq",
                    "runner",
                    "proxy",
                    "registry",
                ]
            } else {
                &["forge", "postgres", "runner", "proxy", "registry"]
            };
            ensure!(
                row["samples"].as_u64().unwrap_or(0) >= 2
                    && services.iter().all(|&s| RESOURCES
                        .iter()
                        .all(|&key| row["services"][s][key].is_u64())),
                "{window}.{side} incomplete service sampling"
            );
            let total = &mut row["total"];
            for key in RESOURCES {
                ensure!(
                    total[key].is_u64(),
                    "missing or invalid {window}.{side}.{key}"
                );
            }
            ensure!(
                e7::number(total, "mean_pss_bytes")? > 0.
                    && e7::number(total, "peak_pss_bytes")? >= e7::number(total, "mean_pss_bytes")?,
                "{window}.{side} inconsistent PSS"
            );
            total["cpu_seconds"] = json!(e7::number(total, "cpu_ms")? / 1000.);
        }
        for key in ["cpu_ms", "mean_pss_bytes", "peak_pss_bytes"] {
            if pair["forge"]["total"][key].as_u64() > pair["ce"]["total"][key].as_u64() {
                misses.push(format!("{window}.{key}"));
            }
        }
    }
    Ok(misses)
}

fn digest(v: &Value, len: usize) -> bool {
    v.as_str()
        .is_some_and(|s| s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn valid_state(name: &str, s: &Value) -> bool {
    match name {
        "git" => {
            digest(&s["main"], 40)
                && digest(&s["refs"], 64)
                && s["branches"] == 32
                && s["reporter"] == "read-only"
                && s["developer"] == "write"
                && s["outsider"] == "denied"
        }
        "api" => digest(&s["head"], 40) && s["verified"] == 20 && s["outsider"] == 404,
        "ci" => {
            digest(&s["sha"], 40)
                && s["status"] == "success"
                && s["artifact_verified"] == true
                && s["jobs"] == json!(["producer", "consumer"])
                && s["outsider"] == 404
        }
        "registry" => {
            s["first_release_verified"] == true
                && ["manifest", "file"].iter().all(|&k| {
                    s[k].as_str()
                        .and_then(|d| d.strip_prefix("sha256:"))
                        .is_some_and(|d| d.len() == 64 && d.bytes().all(|v| v.is_ascii_hexdigit()))
                })
                && s["reporter_publish"] == json!({"generic":403,"oci":401})
                && s["outsider_read"] == json!({"generic":404,"oci":401})
        }
        "ui" => {
            s["title"].as_str().is_some_and(|s| !s.is_empty())
                && s["state"] == "opened"
                && s["description"] == "Review **release**"
                && s["outsider"] == 404
        }
        _ => false,
    }
}

// Global IDs and artifact bytes include server-assigned pipeline numbers.
// Check each side's own links before comparing the portable observations.
fn manifest(s: &Value) -> bool {
    let m = &s["marker"];
    let p = &s["pipelines"];
    let distinct = |ids: &[&Value]| {
        let unique = ids
            .iter()
            .filter_map(|v| v.as_u64().filter(|&n| n > 0))
            .collect::<std::collections::BTreeSet<_>>();
        unique.len() == ids.len()
    };
    s["origin"].as_str().is_some_and(|s| !s.is_empty())
        && distinct(&[
            &s["projects"]["git"],
            &s["projects"]["registry"],
            &s["projects"]["ci"],
            &s["projects"]["ui"],
        ])
        && distinct(&[&s["work_item"], &m["iid"], &m["deleted"]])
        && distinct(&[&p["first"], &p["last"]])
        && s["events"]
            .as_u64()
            .is_some_and(|n| n >= 44 && n.is_multiple_of(2))
        && m["id"].as_u64().is_some_and(|id| id > 0)
        && m["project_id"] == s["projects"]["ui"]
        && m["retried"] == true
        && m["outsider"] == 404
        && digest(&p["last_artifact_sha256"], 64)
}

fn round(input: &Value, failures: &mut Vec<String>) -> (Value, Value) {
    if input.is_null() {
        failures.push("round skipped".into());
        return (Value::Null, json!({"passed":false,"skipped":true}));
    }
    let raw = &input["raw"];
    let mut out = json!({"resources":input["resources"], "state":input["state"]});
    if let Some(comparison) = input.get("ui_comparison") {
        out["ui_comparison"] = comparison.clone();
        let pixels = &comparison["raw"];
        if pixels["ce_sha256"] != input["state"]["ce"]["capture"]["pixels_sha256"]
            || pixels["forge_sha256"] != input["state"]["forge"]["capture"]["pixels_sha256"]
            || pixels["different_pixels"].as_u64().is_none_or(|n| {
                n > 1450 * 940 || (n == 0) != (pixels["ce_sha256"] == pixels["forge_sha256"])
            })
        {
            failures.push("inconsistent UI comparison".into());
        }
    }
    for side in SIDES {
        for phase in ["warm", "load"] {
            out[phase][side] = stage(&raw[side][phase], phase, side, failures);
        }
    }
    match registry_skew(raw) {
        Ok(v) => out["registry_start_skew"] = v,
        Err(e) => failures.push(e.to_string()),
    }
    let state = &out["state"];
    if !paired_manifest(state) {
        failures.push("invalid project, origin, event or pipeline manifest".into());
    }
    for &(name, ..) in e7::WORKLOADS {
        let a = &state["ce"][name];
        if !valid_state(name, a) || a != &state["forge"][name] {
            failures.push(format!("missing, invalid or divergent {name} state"));
        }
    }
    if state["ce"]["api"]["head"] != state["ce"]["git"]["main"] {
        failures.push("API HEAD differs from Git".into());
    }
    let mut misses = vec![];
    for check in [
        e7::budget(&out["load"]["ce"], &out["load"]["forge"]),
        resources(&mut out["resources"]),
    ] {
        match check {
            Ok(m) => misses.extend(m),
            Err(e) => failures.push(format!("incomplete measurements: {e}")),
        }
    }
    let budget = json!({"passed":misses.is_empty() && failures.is_empty(),"misses":misses});
    failures.extend(misses.iter().map(|m| format!("budget {m}")));
    (out, budget)
}

// tools/e8/project.sh runs after timing. A semantic probe cannot certify the full feature.
fn supplemental(rounds: &Value, checks: &Value, failures: &mut Vec<String>) -> Value {
    let mut result = json!({"client":"tools/e8/project.sh","contracts":checks});
    for key in ["A", "B"] {
        let state = &rounds[key]["state"];
        let a = &state["ce"]["supplemental"];
        let b = &state["forge"]["supplemental"];
        let absent = [a, b, &state["ce"]["capture"], &state["forge"]["capture"]]
            .iter()
            .all(|v| v.is_null() || v.as_object().is_some_and(|o| o.is_empty()));
        if absent && !rounds[key].is_null() {
            failures.push(format!(
                "{key}: missing supplemental checks and browser capture"
            ));
        }
        let mut record = |name: &str, valid: bool| {
            result[key][name] = json!(if absent {
                "skipped"
            } else if valid {
                "covered"
            } else {
                failures.push(format!("{key}: failed supplemental check {name}"));
                "failed"
            });
        };
        let capture = &state["ce"]["capture"];
        record(
            "capture",
            capture == &state["forge"]["capture"]
                && capture["width"] == 1450
                && capture["height"] == 940
                && digest(&capture["pixels_sha256"], 64),
        );
        for (name, contract) in checks.as_object().unwrap() {
            let evidence = &a[name];
            let valid = evidence["statuses"] == contract["http"]
                && match name.as_str() {
                    "standalone_profile" => {
                        evidence["bioUpdatedAndRestored"] == true
                            && evidence["chunks"].as_array().is_some_and(|chunks| {
                                !chunks.is_empty()
                                    && chunks.iter().all(|v| {
                                        v.as_str().is_some_and(|path| {
                                            path.starts_with("/assets/webpack/")
                                                && path.ends_with(".chunk.js")
                                        })
                                    })
                            })
                    }
                    "standalone_access" => {
                        evidence["privateProjectHidden"] == true
                            && evidence["manifestRequiresAuth"] == true
                            && evidence["manifestTag"].is_string()
                            && SIDES
                                .iter()
                                .all(|&s| evidence["manifestTag"] == state[s]["registry"]["tag"])
                    }
                    _ => true,
                };
            record(
                name,
                a[name] == b[name] && a[name]["passed"] == true && valid,
            );
        }
    }
    result
}

// Compare the same operation only. A positive delta means the right side is higher.
fn delta(a: &Value, left: &str, b: &Value, right: &str) -> Value {
    let mut out = json!({});
    let mut compare = |path: &str, x: &Value, y: &Value, fields: &[&str]| {
        for &key in fields {
            if let (Some(x), Some(y)) = (x[key].as_f64(), y[key].as_f64()) {
                out[path][key] = json!(y - x);
            }
        }
    };
    for &(_, ops, ..) in e7::WORKLOADS {
        for &op in ops {
            let (x, y) = (&a["load"][left][op], &b["load"][right][op]);
            compare(op, x, y, &["p50_ms", "p95_ms", "p99_ms", "ops_per_second"]);
            if op == "ci.pipeline" {
                compare(
                    "ci.queue",
                    &x["queue_ms"],
                    &y["queue_ms"],
                    &["p50_ms", "p95_ms", "p99_ms"],
                );
            }
        }
    }
    for window in WINDOWS {
        compare(
            window,
            &a["resources"][window][left]["total"],
            &b["resources"][window][right]["total"],
            &RESOURCES,
        );
    }
    out
}

const TRANSFERS: [(&str, &str); 2] = [("ce", "forge"), ("forge", "ce")];
const STORES: [&str; 12] = [
    "git",
    "access",
    "issues",
    "projects",
    "lfs",
    "uploads",
    "registry",
    "packages",
    "ci",
    "queues",
    "credentials",
    "relations",
];
const READS: [&str; 14] = [
    "delivery",
    "projects",
    "issues",
    "wiki",
    "snippets",
    "boards",
    "merge_request",
    "release",
    "membership",
    "protected_ref",
    "environment",
    "lfs",
    "notifications",
    "integration",
];

// Use the very same checks before allowing the first write and when replaying
// the evidence offline. A successful SQL restore only proves the database copy.
fn preflight(input: &Value, src: &str, dst: &str) -> Result<&'static str> {
    let transfer = &input["exchange"][format!("{src}_to_{dst}")];
    let direct = transfer["direct"]["passed"]
        .as_bool()
        .context("missing direct verdict")?;
    let converted = transfer["converted"]["passed"]
        .as_bool()
        .context("missing conversion verdict")?;
    ensure!(direct || converted, "blocked");
    ensure!(direct != converted, "ambiguous transfer mode");
    let proof = &transfer["proof"];
    let a = &input["rounds"]["A"]["state"];
    let source = &a[src]["origin"];
    ensure!(
        source.as_str().is_some_and(|s| !s.is_empty())
            && source != &a[dst]["origin"]
            && source == &proof["expected"]
            && source == &proof["observed"],
        "wrong or unchanged database origin"
    );
    for key in ["manifest_equal", "restarted", "original_isolated"] {
        ensure!(proof[key] == true, "missing or failed {key}");
    }
    ensure!(
        manifest(&a[src]) && a[src]["events"] == 44,
        "incomplete source manifest"
    );
    let copy = &transfer["direct"];
    let hash = &copy["source_sha256"];
    ensure!(
        copy["projects"] == 4
            && digest(hash, 64)
            && copy["restore"] == "passed"
            && copy["origins"] == json!([source]),
        "unverified SQL copy or incorrect origin"
    );
    if converted {
        let report = &transfer["converted"];
        ensure!(
            report["version"] == 1
                && report["source_sha256"] == *hash
                && report["origin"] == *source,
            "conversion belongs to a different checkpoint"
        );
        ensure!(
            report["complete"] == true && report["single_checkpoint"] == true,
            "incomplete conversion or supplemental recovery"
        );
        for key in STORES {
            ensure!(
                report["checks"][key] == true,
                "failed conversion check {key}"
            );
        }
    }
    for key in READS {
        ensure!(proof["reads"][key] == true, "failed restored read {key}");
    }
    ensure!(
        proof["client_verified"] == true,
        "unverified Git, artifact or package reads"
    );
    Ok(if direct { "direct" } else { "converted" })
}

fn transfer(input: &Value, src: &str, dst: &str) -> Result<&'static str> {
    let mode = preflight(input, src, dst)?;
    let a = &input["rounds"]["A"]["state"];
    let b = &input["rounds"]["B"]["state"];
    ensure!(
        a[src]["origin"] == b[dst]["origin"],
        "round B lost the inherited origin"
    );
    ensure!(
        b[dst]["durable_edit"] == true && b[dst]["durable_delete"] == true,
        "inherited modification or deletion missing after restart"
    );
    ensure!(
        b[dst]["delivery_count"] == 1
            && b[dst]["new_deleted_iid"]
                .as_u64()
                .zip(a[src]["marker"]["deleted"].as_u64())
                .is_some_and(|(fresh, inherited)| fresh > inherited),
        "missing or duplicate delivery, or reused issue IID"
    );
    // The marker alone cannot prove that B ran against the inherited work item,
    // Git refs and packages. Compare the output of the second workload as well.
    ensure!(
        [&a[src], &b[dst]].iter().all(|s| manifest(s)
            && e7::WORKLOADS
                .iter()
                .all(|&(name, ..)| valid_state(name, &s[name]))),
        "missing or invalid source or target objects"
    );
    ensure!(
        a[src]["events"] == 44
            && b[dst]["events"] == 88
            && a[src]["git"]["main"] == b[dst]["git"]["main"]
            && a[src]["git"]["refs"] != b[dst]["git"]["refs"]
            && a[src]["registry"]["tag"] != b[dst]["registry"]["tag"]
            && a[src]["registry"]["file"] != b[dst]["registry"]["file"],
        "missing event history or unchanged Git and registry state"
    );
    Ok(mode)
}

fn admission(input: &Value) -> Value {
    let mut failures = Vec::new();
    for (src, dst) in TRANSFERS {
        if let Err(e) = preflight(input, src, dst) {
            failures.push(format!("{src}_to_{dst}: {e}"));
        }
    }
    json!({"run_id": input["run_id"], "passed":failures.is_empty(),"failures":failures})
}

fn paired_manifest(state: &Value) -> bool {
    state["ce"]["origin"] != state["forge"]["origin"]
        && state["ce"]["events"] == state["forge"]["events"]
        && SIDES.iter().all(|&s| manifest(&state[s]))
}

// Each status needs an executable case with both a measured request and verified state.
// A successful subset never stands in for the remaining CE contracts.
fn coverage(rounds: &Value, failures: &mut Vec<String>) -> Value {
    let mut definitions: Value =
        serde_json::from_str(include_str!("../tools/e8/coverage.json")).unwrap();
    let extra = supplemental(rounds, &definitions["supplemental"], failures);
    let mut cases = definitions["scenarios"].take();
    for key in ["A", "B"] {
        let r = &rounds[key];
        cases["marker"][key] = json!(if r.is_null() {
            "skipped"
        } else if paired_manifest(&r["state"])
            && (key == "A"
                || SIDES.iter().all(|side| {
                    let item = &r["state"][*side];
                    item["new_deleted_iid"]
                        .as_u64()
                        .zip(item["marker"]["deleted"].as_u64())
                        .is_some_and(|(next, prior)| next > prior)
                }))
        {
            "covered"
        } else {
            "failed"
        });
    }
    for &(name, ops, ..) in e7::WORKLOADS {
        cases[name]["operations"] = json!(ops);
        for key in ["A", "B"] {
            let r = &rounds[key];
            let state = &r["state"];
            let passed = valid_state(name, &state["ce"][name])
                && state["ce"][name] == state["forge"][name]
                && SIDES.iter().all(|&s| {
                    ops.iter()
                        .all(|&op| r["load"][s][op]["ops_per_second"].is_number())
                });
            cases[name][key] = json!(if r.is_null() {
                "skipped"
            } else if passed {
                "covered"
            } else {
                "failed"
            });
        }
    }

    // Every extra read has its own verdict. Missing evidence cannot be inferred
    // from a neighboring operation or from a successful timed workload.
    for (route, role) in probe::catalog().as_object().unwrap() {
        let mappings = &mut definitions["mappings"];
        let expected = if let Some(operation) = route.strip_prefix("GraphQL ") {
            mappings["graphql_operations"]
                .as_array_mut()
                .unwrap()
                .push(json!([operation, route]));
            if operation == probe::PROJECT_QUERY {
                mappings["graphql_roots"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!(["Query.project", route]));
            }
            "verified project data for member and explicit null project for outsider"
        } else {
            mappings["rest"]
                .as_array_mut()
                .unwrap()
                .push(json!([route, route]));
            "verified HTTP 200 response and outsider HTTP 404"
        };
        cases[route] =
            json!({"client":"examples/e8/probe","roles":[role,"outsider"],"expected":expected});
        for key in ["A", "B"] {
            let state = &rounds[key]["state"];
            let status =
                if rounds[key].is_null() || SIDES.iter().all(|&s| state[s]["reads"].is_null()) {
                    if !rounds[key].is_null() {
                        failures.push(format!("{key}: skipped {route}"));
                    }
                    "skipped"
                } else if SIDES
                    .iter()
                    .all(|&s| probe::verified(route, &state[s]["reads"][route], role))
                {
                    "covered"
                } else {
                    failures.push(format!("{key}: failed {route}"));
                    "failed"
                };
            cases[route][key] = json!(status);
        }
    }

    for (page, role) in definitions["browser"].take().as_object().unwrap() {
        let name = format!("Web {page}");
        definitions["mappings"]["web"]
            .as_array_mut()
            .unwrap()
            .push(json!([page, name]));
        let expected =
            json!({"role":role,"status":200,"matched":true,"outsider":404,"hidden":true});
        cases[&name] = json!({"client":"tools/e8/browser.cjs","roles":[role,"outsider"],
            "expected": expected});
        for key in ["A", "B"] {
            let state = &rounds[key]["state"];
            let verdict = if rounds[key].is_null() {
                "skipped"
            } else if SIDES.iter().all(|&s| state[s]["browser"][page].is_null()) {
                failures.push(format!("{key}: skipped {name}"));
                "skipped"
            } else if SIDES.iter().all(|&s| state[s]["browser"][page] == expected) {
                "covered"
            } else {
                failures.push(format!("{key}: failed {name}"));
                "failed"
            };
            cases[&name][key] = json!(verdict);
        }
    }

    let inventory = inventory::summarize(&definitions["mappings"], &cases, &extra, failures);
    json!({"scenarios":cases,"inventory":inventory,"supplemental":extra,"missing":definitions["missing"],
        "scope":"A covered case verifies one contract. Missing features still lack full workloads. Supplemental checks are untimed."})
}

fn recovery_interval(exchange: &Value) -> Result<Value> {
    let fence = &exchange["checkpoint"];
    let resume = &exchange["resume"];
    ensure!(exchange["round_b"] == "completed", "incomplete round B");
    ensure!(
        digest(&fence["attempt"], 32) && fence["attempt"] == resume["attempt"],
        "no uninterrupted paired attempt"
    );
    let ms = |row: &Value, key: &str| {
        row[key]
            .as_u64()
            .filter(|&n| n > 0)
            .with_context(|| format!("missing or invalid {key}"))
    };
    let start = ms(fence, "fence_start_ms")?;
    let reads = ms(resume, "reads_verified_ms")?;
    let writes = ms(resume, "writes_verified_ms")?;
    ensure!(
        start < reads && reads < writes,
        "out-of-order recovery times"
    );
    // Phase durations bound the interval from below. They omit waits and preflight.
    let mut phases = ms(resume, "conversion_and_restart_ms")?;
    for key in [
        "freeze_and_storage_ms",
        "dump_and_direct_ms",
        "conversion_ms",
    ] {
        phases = phases
            .checked_add(ms(fence, key)?)
            .context("phase overflow")?;
    }
    ensure!(
        reads - start >= phases,
        "recovery shorter than transfer phases"
    );
    Ok(json!({"fence_to_reads_ms":reads-start,"fence_to_writes_ms":writes-start}))
}

fn evaluate(input: &Value) -> Value {
    let mut failures = vec![];
    let mut out = json!({"run_id": input["run_id"], "environment":input["environment"],
        "exchange":input["exchange"],"error":input["error"],"baseline_delta":null,
        "recovery":{"verified_manifest_sql_sha256":null,"interval":null}});
    let meta = &input["environment"];
    if input["error"] != "" {
        failures.push("driver failed or did not finish".to_string());
    }
    if input["run_id"].as_str().is_none_or(str::is_empty)
        || meta["ce"]["version"] != "19.6.2"
        || meta["ce"]["revision"] != "1d622aeef067af01274e9569ac3760c8c15c7e1d"
        || meta["ce"]["image"]
            != "sha256:f0e3d703314267518b87f9b46d8065c51e4023d7769f255c1471d16a15922831"
        || meta["clients"]["runner"] != "19.6.0"
        || meta["clients"]["registry"] != "v4.43.0-gitlab"
        || meta["forge"]["require_ce_assets"] != true
        || !digest(&meta["forge"]["revision"], 40)
        || !digest(&meta["forge"]["sha256"], 64)
    {
        failures.push("missing run ID or invalid build identity".into());
    }
    for field in [
        "/clients/git",
        "/clients/node",
        "/clients/chromium",
        "/limits/cpu_max",
        "/limits/memory_max",
        "/limits/cpus",
        "/profile/warmups",
        "/profile/repetitions",
        "/profile/concurrency",
        "/profile/cache",
    ] {
        if meta.pointer(field).is_none_or(|v| v.is_null() || v == "") {
            failures.push(format!("missing environment{field}"));
        }
    }
    if !input["rounds"]["B"].is_null() {
        let resume = &input["exchange"]["resume"];
        if resume["forge_sha256"] != meta["forge"]["sha256"]
            || resume["forge_revision"] != meta["forge"]["revision"]
        {
            failures.push("round B used a different or unverified Forge build".into());
        }
        for (src, dst) in TRANSFERS {
            let path = &input["exchange"][format!("{src}_to_{dst}")]["converted"];
            if path["passed"] == true && path["single_checkpoint"] != true {
                failures.push(format!(
                    "{src}_to_{dst}: supplemental recovery outside the fenced checkpoint"
                ));
            }
        }
    }
    let left = &input["exchange"]["ce_to_forge"]["direct"]["projects"];
    let right = &input["exchange"]["forge_to_ce"]["direct"]["projects"];
    if left != 4 || right != 4 {
        failures.push("expected two isolated four-project databases".into());
    }
    let mut exchanged = true;
    for (src, dst) in TRANSFERS {
        let name = format!("{src}_to_{dst}");
        let mode = transfer(input, src, dst).unwrap_or_else(|e| {
            failures.push(format!("{name}: {e}"));
            exchanged = false;
            "blocked"
        });
        out["transfer_modes"][name] = json!(mode);
    }
    out["direct_passed"] = json!(
        ["ce_to_forge", "forge_to_ce"]
            .iter()
            .all(|&k| out["transfer_modes"][k] == "direct")
    );
    if failures.is_empty() {
        // A restart from a frozen checkpoint can still establish the recovery point.
        // Credit time only for a continuous run of both verified transfers.
        for (src, dst) in TRANSFERS {
            let name = format!("{src}_to_{dst}");
            out["recovery"]["verified_manifest_sql_sha256"][&name] =
                input["exchange"][&name]["direct"]["source_sha256"].clone();
        }
        match recovery_interval(&input["exchange"]) {
            Ok(interval) => out["recovery"]["interval"] = interval,
            Err(error) => failures.push(format!("recovery: {error}")),
        }
    }
    for key in ["A", "B"] {
        let mut errors = vec![];
        let mut source = &input["rounds"][key];
        if key == "B" && !exchanged && !source.is_null() {
            failures.push("B: rejected measurements without proof of a two-way exchange".into());
            source = &Value::Null;
        }
        let (r, mut budget) = round(source, &mut errors);
        failures.extend(errors.iter().map(|msg| format!("{key}: {msg}")));
        if !r.is_null() {
            budget["forge_minus_ce"] = delta(&r, "ce", &r, "forge");
        }
        out["rounds"][key] = r;
        out["budgets"][key] = budget;
    }
    let (a, b) = (&out["rounds"]["A"], &out["rounds"]["B"]);
    if !a.is_null() && !b.is_null() {
        out["baseline_delta"] =
            json!({"ce":delta(a,"ce",b,"ce"),"forge":delta(a,"forge",b,"forge")});
    }
    let coverage = coverage(&out["rounds"], &mut failures);
    if coverage["missing"].as_array().is_none_or(|a| !a.is_empty())
        || coverage["inventory"]
            .as_object()
            .unwrap()
            .values()
            .any(|v| {
                v["unmapped"] != 0
                    || ["A", "B"]
                        .iter()
                        .any(|&r| v[r]["failed"] != 0 || v[r]["skipped"] != 0)
            })
    {
        failures.push("required capabilities lack measured cases".into());
    }
    out["coverage"] = coverage;
    out["passed"] = json!(failures.is_empty());
    out["failures"] = json!(failures);
    out
}

fn main() -> Result<ExitCode> {
    let mut args = env::args_os().skip(1).peekable();
    let reads = args.next_if(|a| a == "--reads").is_some();
    let gate = !reads && args.next_if(|a| a == "--preflight").is_some();
    let path = args
        .next()
        .context("usage: e8 [--preflight|--reads] REPORT_INPUT.json")?;
    ensure!(args.next().is_none(), "unexpected extra argument");
    let input = serde_json::from_slice(&fs::read(path)?)?;
    if reads {
        let results = probe::run(input)?;
        println!("{}", serde_json::to_string_pretty(&results)?);
        let complete = probe::catalog()
            .as_object()
            .unwrap()
            .iter()
            .all(|(route, role)| probe::verified(route, &results[route], role));
        return Ok(if complete {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(2)
        });
    }
    let report = if gate {
        admission(&input)
    } else {
        evaluate(&input)
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(if report["passed"] == true {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        let revision = "a".repeat(40);
        let build = "b".repeat(64);
        let state = json!({
            "git":{"branches":32,"main":revision,"refs":"a".repeat(64),
                "reporter":"read-only","developer":"write","outsider":"denied"},
            "api":{"head":revision,"outsider":404,"verified":20},
            "ci":{"sha":revision,"artifact_verified":true,"jobs":["producer","consumer"],
                "status":"success","outsider":404},
            "registry":{"first_release_verified":true,"tag":"1.0.100",
                "manifest":format!("sha256:{}", "a".repeat(64)),"file":format!("sha256:{build}"),
                "outsider_read":{"generic":404,"oci":401},"reporter_publish":{"generic":403,"oci":401}},
            "ui":{"title":"Work item","state":"opened","description":"Review **release**","outsider":404}
        });
        let definitions: Value =
            serde_json::from_str(include_str!("../tools/e8/coverage.json")).unwrap();
        let mut r = json!({});
        let counters: Value = RESOURCES.into_iter().map(|key| (key, json!(10))).collect();
        for window in WINDOWS {
            for (side, services) in [
                (
                    "ce",
                    &[
                        "ce-postgresql",
                        "ce-gitaly",
                        "ce-puma",
                        "ce-sidekiq",
                        "runner",
                        "proxy",
                        "registry",
                    ][..],
                ),
                (
                    "forge",
                    &["forge", "postgres", "runner", "proxy", "registry"][..],
                ),
            ] {
                let sample = &mut r["resources"][window][side];
                *sample = json!({"samples":60,"elapsed_ms":60_000,"total":counters});
                for &name in services {
                    sample["services"][name] = counters.clone();
                }
            }
        }
        for side in SIDES {
            r["state"][side] = json!({"projects":{"git":1,"registry":2,"ci":3,"ui":4},
                "marker":{"id":12,"iid":2,"project_id":4,"deleted":3,"retried":true,"outsider":404},
                "events":44,"work_item":1,
                "pipelines":{"first":123,"last":144,"last_artifact_sha256":"a".repeat(64)}});
            for (route, role) in probe::catalog().as_object().unwrap() {
                r["state"][side]["reads"][route] = probe::fixture(route, role);
            }
            for (page, role) in definitions["browser"].as_object().unwrap() {
                r["state"][side]["browser"][page] =
                    json!({"role":role,"status":200,"matched":true,"outsider":404,"hidden":true});
            }
            for (name, check) in definitions["supplemental"].as_object().unwrap() {
                r["state"][side]["supplemental"][name] =
                    json!({"passed":true,"statuses":check["http"]});
            }
            r["state"][side]["capture"] =
                json!({"width":1450,"height":940,"pixels_sha256":"a".repeat(64)});
        }
        let mut rows = json!({"warm":[],"load":[]});
        for &(name, ops, warm, load) in e7::WORKLOADS {
            for side in SIDES {
                r["state"][side][name] = state[name].clone();
            }
            for (phase, n) in [("warm", warm), ("load", load)] {
                for &op in ops {
                    let sample = json!({"op":op,"ok":true,"ms":10,"wall_ms":500,"bytes":65536,
                        "start_us":100,"queue_ms":3,"submit_ms":1,"producer_queue_ms":1,"consumer_queue_ms":2});
                    rows[phase].as_array_mut().unwrap().extend(vec![sample; n]);
                }
            }
        }
        r["raw"] = json!({"ce":rows,"forge":rows});
        let mut input = json!({"rounds":{"A":r,"B":r},"run_id":"synthetic","error":"",
            "environment":{
                "ce":{"version":"19.6.2","revision":"1d622aeef067af01274e9569ac3760c8c15c7e1d","image":"sha256:f0e3d703314267518b87f9b46d8065c51e4023d7769f255c1471d16a15922831"},
                "forge":{"revision":revision,"sha256":build,"require_ce_assets":true},
                "clients":{"git":"test","chromium":"test","registry":"v4.43.0-gitlab","node":"test","runner":"19.6.0"},
                "profile":{"warmups":2,"repetitions":20,"concurrency":1,"cache":"disabled"},
                "limits":{"memory_max":1,"cpu_max":1,"cpus":1}}});
        input["exchange"]["round_b"] = json!("completed");
        input["exchange"]["checkpoint"] = json!({"attempt":"b".repeat(32),"fence_start_ms":1000,
            "freeze_and_storage_ms":160,"dump_and_direct_ms":20,"conversion_ms":5});
        input["exchange"]["resume"] = json!({"attempt":"b".repeat(32),"reads_verified_ms":1900,
            "writes_verified_ms":2100,"conversion_and_restart_ms":620,
            "forge_sha256":build,
            "forge_revision":revision});
        for (src, dst) in TRANSFERS {
            input["rounds"]["A"]["state"][src]["origin"] = json!(src);
            let b = &mut input["rounds"]["B"]["state"][dst];
            b["origin"] = json!(src);
            b["new_deleted_iid"] = json!(4);
            b["delivery_count"] = json!(1);
            b["events"] = json!(88);
            b["durable_edit"] = json!(true);
            b["durable_delete"] = json!(true);
            b["registry"]["tag"] = json!("2.0.2");
            b["registry"]["file"] = json!(format!("sha256:{}", "c".repeat(64)));
            b["registry"]["manifest"] = json!(format!("sha256:{}", "d".repeat(64)));
            b["git"]["refs"] = json!("e".repeat(64));
            for (key, side) in [("A", src), ("B", dst)] {
                let state = &mut input["rounds"][key]["state"][side];
                let tag = state["registry"]["tag"].clone();
                let extras = &mut state["supplemental"];
                extras["standalone_profile"]["bioUpdatedAndRestored"] = json!(true);
                extras["standalone_profile"]["chunks"] =
                    json!(["/assets/webpack/profile.chunk.js"]);
                extras["standalone_access"]["privateProjectHidden"] = json!(true);
                extras["standalone_access"]["manifestRequiresAuth"] = json!(true);
                extras["standalone_access"]["manifestTag"] = tag;
            }
            input["exchange"][format!("{src}_to_{dst}")] = json!({
                "direct":{"projects":4,"passed":true,"restore":"passed","origins":[src],"source_sha256":"a".repeat(64)},
                "converted":{"passed":false,"complete":true,"single_checkpoint":true,"version":1,"origin":src,"source_sha256":"a".repeat(64),
                    "checks":STORES.map(|s|(s, true)).into_iter().collect::<std::collections::BTreeMap<_,_>>()},
                "proof":{"observed":src,"expected":src,"manifest_equal":true,
                "reads":READS.map(|s|(s, true)).into_iter().collect::<std::collections::BTreeMap<_,_>>(),
                "client_verified":true,
                "original_isolated":true,"restarted":true}});
        }
        input
    }

    #[test]
    fn a_normalized_image_cannot_replace_the_original_capture() {
        let mut input = fixture();
        let round = &mut input["rounds"]["A"];
        round["ui_comparison"] = json!({
            "raw":{"ce_sha256":"a".repeat(64),"forge_sha256":"b".repeat(64),"different_pixels":13},
            "normalized":{"different_pixels":0}
        });
        round["state"]["forge"]["capture"]["pixels_sha256"] = json!("b".repeat(64));
        let result = evaluate(&input);
        assert_eq!(result["coverage"]["supplemental"]["A"]["capture"], "failed");
        assert_eq!(
            result["rounds"]["A"]["ui_comparison"]["raw"]["different_pixels"],
            13
        );
        input["rounds"]["A"]["ui_comparison"]["raw"]["different_pixels"] = json!(0);
        let result = evaluate(&input);
        assert!(
            result["failures"]
                .as_array()
                .unwrap()
                .contains(&json!("A: inconsistent UI comparison"))
        );
        assert_eq!(result["budgets"]["A"]["passed"], false);
    }

    #[test]
    fn recovery_requires_one_continuous_verified_exchange() {
        let mut input = fixture();
        let result = evaluate(&input);
        assert_eq!(
            result["recovery"]["interval"],
            json!({"fence_to_reads_ms":900,"fence_to_writes_ms":1100})
        );
        for (field, value) in [
            ("attempt", Value::Null),
            ("attempt", json!("c".repeat(32))),
            ("reads_verified_ms", json!(999)),
            ("writes_verified_ms", Value::Null),
            ("writes_verified_ms", json!(1899)),
            ("conversion_and_restart_ms", json!(800)),
            ("conversion_and_restart_ms", json!(u64::MAX)),
        ] {
            let mut bad = input.clone();
            bad["exchange"]["resume"][field] = value;
            let report = evaluate(&bad);
            assert!(report["recovery"]["interval"].is_null());
            assert!(
                report["failures"][0]
                    .as_str()
                    .unwrap()
                    .starts_with("recovery:")
            );
            assert_eq!(
                report["recovery"]["verified_manifest_sql_sha256"]["ce_to_forge"],
                "a".repeat(64)
            );
            assert!(report["baseline_delta"]["forge"].is_object());
        }
        input["exchange"]["round_b"] = json!("interrupted");
        assert!(evaluate(&input)["recovery"]["interval"].is_null());
        input["exchange"]["round_b"] = json!("completed");
        input["exchange"]["forge_to_ce"]["proof"]["manifest_equal"] = json!(false);
        let report = evaluate(&input);
        assert!(report["recovery"]["interval"].is_null());
        assert!(report["recovery"]["verified_manifest_sql_sha256"].is_null());
    }

    #[test]
    fn no_second_round_on_an_unverified_restore() {
        let mut input = fixture();
        input["rounds"]["B"] = Value::Null;
        input["exchange"]["ce_to_forge"]["direct"]["passed"] = json!(false);
        input["exchange"]["ce_to_forge"]["converted"]["passed"] = json!(true);
        assert_eq!(admission(&input)["passed"], true);
        for pointer in [
            "/ce_to_forge/converted/complete",
            "/ce_to_forge/converted/single_checkpoint",
            "/ce_to_forge/direct/projects",
            "/ce_to_forge/converted/checks/queues",
            "/ce_to_forge/converted/checks/ci",
            "/ce_to_forge/converted/source_sha256",
            "/ce_to_forge/direct/origins",
            "/forge_to_ce/proof/client_verified",
            "/forge_to_ce/proof/reads/notifications",
            "/forge_to_ce/proof/original_isolated",
        ] {
            let mut bad = input.clone();
            *bad["exchange"].pointer_mut(pointer).unwrap() = Value::Null;
            assert_eq!(admission(&bad)["passed"], false, "{pointer}");
        }
        for (key, value) in [
            ("durable_delete", json!(false)),
            ("new_deleted_iid", json!(3)),
            ("delivery_count", json!(2)),
            ("delivery_count", Value::Null),
        ] {
            let mut bad = fixture();
            bad["rounds"]["B"]["state"]["ce"][key] = value;
            assert_eq!(evaluate(&bad)["budgets"]["B"]["skipped"], true, "{key}");
        }
    }

    #[test]
    fn changed_round_cannot_hide_regressions() {
        let mut input = fixture();
        let r = &mut input["rounds"]["B"];
        for v in r["raw"]["forge"]["load"].as_array_mut().unwrap() {
            if v["op"] == "git.https.clone" {
                v["ms"] = json!(10.001);
            }
            if v["op"] == "ci.pipeline" {
                v["queue_ms"] = json!(3.001);
            }
        }
        for key in ["cpu_ms", "mean_pss_bytes", "peak_pss_bytes"] {
            r["resources"]["load"]["forge"]["total"][key] = json!(10_000_000_000u64);
        }
        let result = evaluate(&input);
        assert_eq!(result["budgets"]["A"]["passed"], true);
        let misses = result["budgets"]["B"]["misses"].as_array().unwrap();
        assert_eq!(misses.len(), 6);
        for field in [
            "git.https.clone.p95_ms",
            "git.https.clone.ops_per_second",
            "ci.queue.p95_ms",
            "load.cpu_ms",
            "load.mean_pss_bytes",
            "load.peak_pss_bytes",
        ] {
            assert!(
                misses.contains(&json!(field)),
                "missing {field} in {misses:?}"
            );
        }
        assert!(
            result["baseline_delta"]["forge"]["git.https.clone"]["p99_ms"]
                .as_f64()
                .unwrap()
                > 0.
        );
        assert_eq!(result["baseline_delta"]["ce"]["ci.queue"]["p95_ms"], 0.);
    }

    #[test]
    fn no_credit_for_errors_or_missing_evidence() {
        let mut input = fixture();
        let r = &mut input["rounds"]["A"];
        let fast = &mut r["raw"]["forge"]["load"][0];
        fast["ms"] = json!(0.001);
        fast["ok"] = json!(false);
        fast["timeout"] = json!(true);
        r["resources"]["idle"]["ce"]["total"]["tcp_rx_bytes"] = Value::Null;
        r["state"]["forge"]["ci"]["artifact_verified"] = json!(false);
        r["state"]["ce"]["supplemental"] = json!({"wiki":{"passed":true}});
        r["state"]["forge"]["supplemental"] = json!({"wiki":{"passed":false}});
        for (s, c) in [("ce", "a"), ("forge", "b")] {
            r["state"][s]["capture"] =
                json!({"width":1450,"height":940,"pixels_sha256":c.repeat(64)});
        }
        input["rounds"]["B"] = Value::Null;
        let result = evaluate(&input);
        let stats = &result["rounds"]["A"]["load"]["forge"]["git.https.clone"];
        assert_eq!(stats["errors"], 1);
        assert_eq!(stats["timeouts"], 1);
        assert!(stats["ops_per_second"].is_null());
        assert_eq!(result["budgets"]["A"]["passed"], false);
        assert_eq!(result["budgets"]["B"]["skipped"], true);
        assert!(
            result["failures"]
                .as_array()
                .unwrap()
                .contains(&json!("A: failed supplemental check wiki"))
        );
        assert_eq!(result["coverage"]["scenarios"]["ci"]["A"], "failed");
        assert_eq!(result["coverage"]["supplemental"]["A"]["capture"], "failed");
        let web = &result["coverage"]["inventory"]["web"];
        assert_eq!(
            web["B"]["skipped"],
            web["mappings"].as_array().unwrap().len()
        );
        assert_eq!(result["passed"], false);
    }

    #[test]
    fn supplemental_recovery_and_mixed_builds_are_diagnostic_only() {
        let mut input = fixture();
        input["exchange"]["resume"]["forge_sha256"] = json!("f".repeat(64));
        input["exchange"]["ce_to_forge"]["direct"]["projects"] = json!(762);
        let path = &mut input["exchange"]["ce_to_forge"];
        path["direct"]["passed"] = json!(false);
        path["converted"]["passed"] = json!(true);
        path["converted"]["single_checkpoint"] = json!(false);
        assert_eq!(admission(&input)["run_id"], input["run_id"]);
        assert_eq!(admission(&input)["passed"], false);
        let result = evaluate(&input);
        assert_eq!(result["passed"], false);
        assert_eq!(result["transfer_modes"]["ce_to_forge"], "blocked");
        for msg in [
            "supplemental recovery",
            "unverified Forge build",
            "four-project databases",
        ] {
            assert!(
                result["failures"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e.as_str().unwrap().contains(msg))
            );
        }
    }

    #[test]
    fn completed_round_requires_supplemental_evidence() {
        let mut input = fixture();
        for side in SIDES {
            let state = &mut input["rounds"]["B"]["state"][side];
            state["supplemental"] = Value::Null;
            state["capture"] = Value::Null;
        }
        let report = evaluate(&input);
        assert_eq!(
            report["coverage"]["supplemental"]["B"]["capture"],
            "skipped"
        );
        assert!(
            report["failures"]
                .as_array()
                .unwrap()
                .contains(&json!("B: missing supplemental checks and browser capture"))
        );
    }

    #[test]
    fn both_origins_must_move_and_conversion_is_separate() {
        let mut input = fixture();
        let result = evaluate(&input);
        assert_eq!(result["direct_passed"], true);
        assert_eq!(
            result["failures"],
            json!(["required capabilities lack measured cases"])
        );
        assert_eq!(result["passed"], false);
        assert_eq!(result["coverage"]["inventory"]["web"]["A"]["missing"], 114);
        let rest = &result["coverage"]["inventory"]["rest"];
        assert_eq!(
            rest["A"]["covered"],
            rest["mappings"].as_array().unwrap().len()
        );
        let path = &mut input["exchange"]["ce_to_forge"];
        path["direct"]["passed"] = json!(false);
        path["converted"]["passed"] = json!(true);
        let result = evaluate(&input);
        assert_eq!(result["transfer_modes"]["ce_to_forge"], "converted");
        assert_eq!(result["direct_passed"], false);
        input["rounds"]["B"]["state"]["forge"]["origin"] = json!("forge");
        assert!(transfer(&input, "ce", "forge").is_err());
        assert_eq!(evaluate(&input)["budgets"]["B"]["skipped"], true);
        input["exchange"]["forge_to_ce"]["proof"]["manifest_equal"] = json!(false);
        assert!(transfer(&input, "forge", "ce").is_err());
    }

    #[test]
    fn matching_statuses_do_not_prove_a_restored_profile_or_a_private_release() {
        let mut input = fixture();
        for side in SIDES {
            let checks = &mut input["rounds"]["B"]["state"][side]["supplemental"];
            checks["standalone_profile"]["bioUpdatedAndRestored"] = json!(false);
            checks["standalone_access"]["manifestTag"] = json!("1.0.100");
        }
        let report = evaluate(&input);
        for name in ["standalone_profile", "standalone_access"] {
            assert_eq!(report["coverage"]["supplemental"]["B"][name], "failed");
        }
    }

    #[test]
    fn browser_evidence_checks_the_page_and_both_roles_in_each_round() {
        let mut input = fixture();
        let page = "repository/new tag";
        for (field, bad) in [
            ("role", json!("reporter")),
            ("hidden", json!(false)),
            ("matched", json!(false)),
            ("outsider", json!(200)),
            ("status", Value::Null),
        ] {
            let mut broken = input.clone();
            for side in SIDES {
                broken["rounds"]["B"]["state"][side]["browser"][page][field] = bad.clone();
            }
            let report = evaluate(&broken);
            assert_eq!(report["coverage"]["inventory"]["web"]["B"]["failed"], 1);
            assert_eq!(
                report["coverage"]["scenarios"]["Web repository/new tag"]["A"],
                "covered"
            );
            assert!(
                report["failures"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("B: failed Web repository/new tag"))
            );
        }
        for side in SIDES {
            input["rounds"]["A"]["state"][side]["browser"][page] = Value::Null;
        }
        assert_eq!(
            evaluate(&input)["coverage"]["inventory"]["web"]["A"]["skipped"],
            1
        );
    }

    #[test]
    fn read_coverage_requires_both_roles_on_both_stacks() {
        let mut input = fixture();
        let route = "GET /projects/:id/repository/branches";
        for key in ["role", "status", "matched", "outsider"] {
            let read = &mut input["rounds"]["B"]["state"]["forge"]["reads"][route];
            let orig = read[key].take();
            let report = evaluate(&input);
            assert_eq!(report["coverage"]["inventory"]["rest"]["B"]["failed"], 1);
            assert_eq!(report["coverage"]["scenarios"][route]["A"], "covered");
            input["rounds"]["B"]["state"]["forge"]["reads"][route][key] = orig;
        }
        for side in SIDES {
            input["rounds"]["B"]["state"][side]["reads"] = Value::Null;
        }
        let report = evaluate(&input);
        assert_eq!(report["coverage"]["scenarios"][route]["B"], "skipped");
    }

    #[test]
    fn matching_unauthorized_writes_fail_the_revocation_check() {
        let mut input = fixture();
        for side in SIDES {
            let check = &mut input["rounds"]["B"]["state"][side]["supplemental"]["revocation"];
            // Both stacks wrongly permit the Reporter to create a branch.
            assert_eq!(check["statuses"][7], 403);
            check["statuses"][7] = json!(201);
        }
        let report = evaluate(&input);
        assert_eq!(
            report["coverage"]["supplemental"]["A"]["revocation"],
            "covered"
        );
        assert_eq!(
            report["coverage"]["supplemental"]["B"]["revocation"],
            "failed"
        );
        assert_eq!(report["coverage"]["inventory"]["rest"]["B"]["failed"], 3);
    }

    #[test]
    fn mapped_rest_checks_exist_in_the_ce_catalog() {
        let catalog: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/ce-19.6.2/ce-19.6.2-registered-routes.json"
        ))
        .unwrap();
        let inventory = coverage(&Value::Null, &mut vec![]);
        let mut seen = std::collections::BTreeSet::new();
        for mapping in inventory["inventory"]["rest"]["mappings"]
            .as_array()
            .unwrap()
        {
            let route = mapping[0].as_str().unwrap();
            assert!(seen.insert(route));
            let (method, path) = route.split_once(' ').unwrap();
            assert!(
                catalog["routes"]
                    .as_array()
                    .unwrap()
                    .contains(&json!([method, path]))
            );
        }
    }
}
