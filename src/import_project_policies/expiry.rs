use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Deserialize, Serialize)]
struct Policy {
    cadence: String,
    enabled: bool,
    keep_n: Option<i32>,
    older_than: Option<String>,
    name_regex: Option<String>,
    name_regex_keep: Option<String>,
    next_run_at: Option<DateTime<Utc>>,
}

fn disabled(value: Value) -> Result<Value> {
    let source = value
        .as_object()
        .context("expected a container expiration policy object")?;
    for field in [
        "cadence",
        "enabled",
        "keep_n",
        "older_than",
        "name_regex",
        "name_regex_keep",
        "next_run_at",
    ] {
        ensure!(
            source.contains_key(field),
            "container expiration policy missing {field}"
        );
    }
    let policy: Policy = serde_json::from_value(value)?;
    ensure!(
        !policy.enabled,
        "an enabled container expiration policy cannot be retained without a cleanup scheduler"
    );
    ensure!(
        matches!(
            policy.cadence.as_str(),
            "1d" | "7d" | "14d" | "1month" | "3month"
        ),
        "unsupported container expiration cadence"
    );
    ensure!(
        policy
            .keep_n
            .is_none_or(|value| matches!(value, 1 | 5 | 10 | 25 | 50 | 100)),
        "unsupported container expiration keep_n"
    );
    ensure!(
        policy.older_than.as_deref().is_none_or(|value| matches!(
            value,
            "1d" | "3d" | "7d" | "14d" | "30d" | "60d" | "90d" | "180d" | "365d" | "730d" | "1095d"
        )),
        "unsupported container expiration older_than"
    );
    for pattern in [
        policy.name_regex.as_deref(),
        policy.name_regex_keep.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        ensure!(
            pattern.chars().count() <= 255 && !pattern.contains('\0'),
            "invalid container expiration pattern length"
        );
    }
    let next_run = policy
        .next_run_at
        .as_ref()
        .map(|timestamp| timestamp.to_rfc3339_opts(SecondsFormat::Millis, true));
    let mut result = serde_json::to_value(policy)?;
    result["next_run_at"] = serde_json::to_value(next_run)?;
    Ok(result)
}

pub(super) fn load(dir: &Path, api: Option<&Value>, source_project: i64) -> Result<Value> {
    let export = super::relation::<Value>(dir, "container_expiration_policy.ndjson")?
        .map(|row| {
            ensure!(
                row["project_id"].as_i64() == Some(source_project),
                "container expiration policy source project ID disagrees with --source-project"
            );
            disabled(row)
        })
        .transpose()?;
    let api = api.cloned().map(disabled).transpose()?;
    ensure!(
        export
            .as_ref()
            .zip(api.as_ref())
            .is_none_or(|(export, api)| export == api),
        "export and project API disagree on container expiration policy"
    );
    export
        .or(api)
        .context("no project-scoped disabled container expiration policy found")
}
