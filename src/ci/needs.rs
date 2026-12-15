use super::config::Job;
use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize, de};
use std::collections::{HashMap, HashSet};
use yaml_serde::Value;

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Need {
    Name(String),
    Options(Options),
    Pipeline(CrossPipeline),
}

pub(super) fn deserialize_optional<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Vec<Need>>, D::Error> {
    let entries = match Option::<Value>::deserialize(deserializer)? {
        None => return Ok(None),
        Some(Value::Sequence(entries)) => entries,
        Some(mapping @ Value::Mapping(_)) => vec![mapping],
        Some(_) => return Err(de::Error::custom("needs must be a mapping or a list")),
    };
    entries
        .into_iter()
        .map(|entry| yaml_serde::from_value(entry).map_err(de::Error::custom))
        .collect::<std::result::Result<_, _>>()
        .map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Options {
    job: String,
    #[serde(default)]
    optional: bool,
    artifacts: Option<bool>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CrossPipeline {
    pub pipeline: String,
    pub job: String,
    #[serde(default)]
    pub optional: bool,
    pub artifacts: Option<bool>,
}

impl Need {
    pub(super) fn options(&self) -> Option<(&str, bool, bool)> {
        match self {
            Self::Name(name) => Some((name, false, true)),
            Self::Options(need) => Some((&need.job, need.optional, need.artifacts.unwrap_or(true))),
            Self::Pipeline(_) => None,
        }
    }
}

pub(super) fn resolve(jobs: &mut [Job]) -> Result<()> {
    let stages: HashMap<_, _> = jobs
        .iter()
        .map(|j| (j.name.clone(), (j.index, j.rule_error.clone())))
        .collect();
    for job in jobs.iter_mut() {
        if job.rule_error.is_some() {
            continue;
        }
        let Some(config) = job.configured_needs.as_ref() else {
            continue;
        };
        ensure!(config.len() <= 50, "a job may need at most 50 jobs");
        let mut names = Vec::new();
        let mut artifacts = Vec::new();
        let mut seen = HashSet::new();
        for need in config {
            if let Need::Pipeline(need) = need {
                ensure!(
                    job.bridge_target.is_none(),
                    "trigger jobs cannot use needs:pipeline:job"
                );
                ensure!(
                    job.cross_pipeline_needs.len() < 5,
                    "a job may need at most five cross-pipeline jobs"
                );
                ensure!(
                    !need.pipeline.is_empty()
                        && need.pipeline.len() <= 255
                        && !need.pipeline.chars().any(char::is_control)
                        && !need.job.is_empty()
                        && need.job.chars().count() <= 255
                        && !need.job.chars().any(char::is_control),
                    "invalid cross-pipeline dependency"
                );
                job.cross_pipeline_needs.push(need.clone());
            }
        }
        for (name, optional, download) in config.iter().filter_map(Need::options) {
            ensure!(
                !name.is_empty() && name.chars().count() <= 255 && !name.contains('\0'),
                "invalid needed job name"
            );
            ensure!(seen.insert(name), "duplicate need {name}");
            let Some((stage, rule_error)) = stages.get(name) else {
                ensure!(optional, "job {} needs an undefined job {name}", job.name);
                continue;
            };
            if optional && rule_error.is_some() {
                continue;
            }
            if let Some(error) = rule_error {
                anyhow::bail!(
                    "'{}' job needs '{name}' job, but the rules for '{name}' could not be evaluated: {error}",
                    job.name
                );
            }
            ensure!(
                *stage <= job.index,
                "job {} needs a later stage job {name}",
                job.name
            );
            names.push(name.to_owned());
            if download
                && job
                    .dependencies
                    .as_ref()
                    .is_none_or(|deps| deps.iter().any(|n| n == name))
            {
                artifacts.push(name.to_owned());
            }
        }
        if let Some(deps) = &job.dependencies {
            ensure!(
                deps.iter().all(|n| names.contains(n)),
                "artifact dependencies must be included in needs"
            );
        }
        job.needs = Some(names);
        job.dependencies = Some(artifacts);
    }

    // Across stages edges point backwards. A cycle may still exist within a stage.
    let mut resolved = HashSet::new();
    loop {
        let before = resolved.len();
        for job in jobs.iter() {
            if job
                .needs
                .as_ref()
                .is_none_or(|needs| needs.iter().all(|n| resolved.contains(n.as_str())))
            {
                resolved.insert(job.name.as_str());
            }
        }
        if resolved.len() == jobs.len() {
            return Ok(());
        }
        ensure!(before != resolved.len(), "circular job needs");
    }
}

/// The caller serializes scheduling, retries, claims and completion with the pipeline row lock.
pub(super) async fn advance(
    db: &mut sqlx::PgConnection,
    pipeline: i64,
    conditional: bool,
) -> sqlx::Result<()> {
    loop {
        let changed=sqlx::query("WITH inputs AS (
            SELECT job.id,job.manual_job,job.retry_actor,job.delayed_seconds,job.run_when,job.environment_id,
              coalesce(bool_or(p.status='failed' AND NOT p.allow_failure),false) AS failed,
              coalesce(bool_or(p.status='canceled' AND NOT p.allow_failure),false) AS canceled,
              coalesce(bool_or(job.needs IS NOT NULL
                  AND (p.status='skipped' OR (p.status='manual' AND p.allow_failure))),false) AS dag_skipped,
              coalesce(bool_or(p.status IN ('pending','running','canceling','scheduled')
                  OR (p.status='manual' AND NOT p.allow_failure)
                  OR (p.status='created' AND (job.needs IS NOT NULL OR NOT p.manual_job OR NOT p.allow_failure OR p.retry_actor IS NOT NULL))),false) AS waiting
            FROM ci_jobs job LEFT JOIN ci_jobs p ON p.pipeline_id=job.pipeline_id AND NOT p.retried
                AND ((job.needs IS NULL AND p.stage_index<job.stage_index) OR p.name=ANY(job.needs))
            WHERE job.pipeline_id=$1 AND NOT job.retried AND job.status='created'
            GROUP BY job.id
        ), gates AS (
            SELECT *, CASE
                WHEN dag_skipped THEN run_when='always'
                WHEN failed THEN run_when<>'on_success'
                WHEN canceled THEN false
                ELSE run_when<>'on_failure'
            END AS start
            FROM inputs WHERE dag_skipped OR NOT waiting OR (NOT $2 AND (failed OR canceled))
        ), ready AS (
            SELECT id,CASE WHEN NOT start THEN 'skipped' WHEN manual_job AND retry_actor IS NULL THEN 'manual'
                           WHEN delayed_seconds IS NOT NULL AND retry_actor IS NULL THEN 'scheduled'
                           WHEN environment_id IS NOT NULL AND ci_job_has_outdated_deployment(id)
                           THEN 'failed' ELSE 'pending' END status
            FROM gates
        ) UPDATE ci_jobs j SET status=r.status,pending_at=CASE WHEN r.status='pending' THEN clock_timestamp() END,
            failure_reason=CASE WHEN r.status='failed' THEN 'failed_outdated_deployment_job' ELSE j.failure_reason END,
            finished_at=CASE WHEN r.status='failed' THEN clock_timestamp() ELSE j.finished_at END,
            scheduled_at=CASE WHEN r.status='scheduled' THEN clock_timestamp() + j.delayed_seconds * interval '1 second' END
          FROM ready r WHERE j.id=r.id").bind(pipeline).bind(conditional).execute(&mut *db).await?.rows_affected();
        if changed == 0 {
            return Ok(());
        }
    }
}

// CE revisits skipped dependents of an optional manual job when someone later plays it.
pub(crate) async fn resume_dependents(
    db: &mut sqlx::PgConnection,
    pipeline: i64,
    id: i64,
) -> sqlx::Result<()> {
    sqlx::query("WITH RECURSIVE children(name) AS (
        SELECT name FROM ci_jobs WHERE id=$2 AND pipeline_id=$1
        UNION SELECT j.name FROM ci_jobs j JOIN children c ON c.name=ANY(j.needs)
        WHERE j.pipeline_id=$1 AND NOT j.retried AND j.status='skipped'
    ) UPDATE ci_jobs SET status='created',pending_at=NULL,finished_at=NULL
    WHERE pipeline_id=$1 AND NOT retried AND status='skipped' AND name IN (SELECT name FROM children)")
    .bind(pipeline).bind(id).execute(db).await?;
    Ok(())
}
