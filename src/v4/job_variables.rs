use super::{bad_request, issues, pipeline_cancel::LockedPipeline, pipeline_variables};
use crate::{
    App,
    access::{WebResult, internal},
    ci::secrets::Scope,
};
use serde::Deserialize;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Input {
    key: String,
    value: String,
    variable_type: Option<String>,
}

impl From<Input> for pipeline_variables::Input {
    fn from(value: Input) -> Self {
        Self {
            key: value.key,
            value: Some(value.value),
            variable_type: value.variable_type,
            raw: false,
        }
    }
}

#[derive(FromRow)]
struct Stored {
    id: i64,
    key: String,
    encrypted_value: Vec<u8>,
    variable_type: String,
}

pub(super) struct Variable {
    pub id: i64,
    pub key: String,
    pub value: String,
    pub variable_type: String,
}

pub(super) async fn validate(
    locked: &mut LockedPipeline,
    job: i64,
    inputs: &mut [pipeline_variables::Input],
) -> WebResult<()> {
    if inputs.is_empty() {
        return Ok(());
    }
    let manual: Option<bool> = sqlx::query_scalar(
        "SELECT manual_job AND bridge_includes IS NULL
         FROM ci_jobs WHERE pipeline_id=$1 AND id=$2",
    )
    .bind(locked.pipeline)
    .bind(job)
    .fetch_optional(&mut *locked.tx)
    .await
    .map_err(internal)?;
    if manual != Some(true) {
        return Err(bad_request("Job variables require a manual job"));
    }
    pipeline_variables::validate(&mut locked.tx, locked.project, locked.permission, inputs)
        .await
        .map_err(|error| {
            if error.1 == pipeline_variables::POLICY_DENIAL {
                issues::forbidden()
            } else {
                error
            }
        })
}

pub(super) async fn save(
    app: &App,
    db: &mut PgConnection,
    project: Uuid,
    job: i64,
    inputs: impl IntoIterator<Item = (String, String, String)>,
) -> WebResult<()> {
    for (key, value, kind) in inputs {
        let encrypted = app
            .ci_key
            .seal(project, &key, Scope::ManualJob(job), &value)
            .map_err(internal)?;
        sqlx::query(
            "INSERT INTO ci_manual_job_variables (job_id,key,encrypted_value,variable_type)
             VALUES ($1,$2,$3,$4)",
        )
        .bind(job)
        .bind(key)
        .bind(encrypted)
        .bind(kind)
        .execute(&mut *db)
        .await
        .map_err(internal)?;
    }
    Ok(())
}

pub(super) fn values(
    inputs: Vec<pipeline_variables::Input>,
) -> impl Iterator<Item = (String, String, String)> {
    inputs.into_iter().map(|value| {
        (
            value.key,
            value.value.unwrap_or_default(),
            value.variable_type.unwrap_or_else(|| "env_var".into()),
        )
    })
}

pub(super) async fn load(
    app: &App,
    db: &mut PgConnection,
    project: Uuid,
    job: i64,
) -> WebResult<Vec<Variable>> {
    let rows: Vec<Stored> = sqlx::query_as(
        "SELECT v.id,v.key,v.encrypted_value,v.variable_type FROM ci_manual_job_variables v
         JOIN ci_jobs j ON j.id=v.job_id JOIN ci_pipelines p ON p.id=j.pipeline_id
         WHERE v.job_id=$1 AND p.project_id=$2 AND j.manual_job AND j.bridge_includes IS NULL
         ORDER BY v.id",
    )
    .bind(job)
    .bind(project)
    .fetch_all(db)
    .await
    .map_err(internal)?;
    rows.into_iter()
        .map(|variable| {
            Ok(Variable {
                id: variable.id,
                value: app
                    .ci_key
                    .open(
                        project,
                        &variable.key,
                        Scope::ManualJob(job),
                        &variable.encrypted_value,
                    )
                    .map_err(internal)?,
                key: variable.key,
                variable_type: variable.variable_type,
            })
        })
        .collect()
}
