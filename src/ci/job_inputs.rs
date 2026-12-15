use super::{inputs, secrets::Scope};
use crate::{
    App,
    access::{WebError, WebResult, internal, missing},
    v4::bad_request,
};
use anyhow::{Context, Result, ensure};
use axum::{
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, types::Json};
use std::collections::BTreeMap;
use uuid::Uuid;
use yaml_serde::Mapping;

const MAX_VALUE_BYTES: usize = 1024;
const KEY: &str = "job_inputs";

pub(crate) type Specifications = Vec<(String, Specification)>;
pub(crate) type Values = IndexMap<String, Value>;

#[derive(Default)]
pub(crate) struct Overrides {
    values: Values,
    keep_defaults: bool,
}

impl Overrides {
    pub(crate) fn rest(values: Values) -> Self {
        Self {
            values,
            keep_defaults: true,
        }
    }

    pub(crate) fn graphql(values: Values) -> Self {
        Self {
            values,
            keep_defaults: false,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

pub(crate) enum SetError {
    Invalid(String),
    Web(WebError),
}

impl From<WebError> for SetError {
    fn from(error: WebError) -> Self {
        Self::Web(error)
    }
}

impl From<SetError> for WebError {
    fn from(error: SetError) -> Self {
        match error {
            SetError::Invalid(_) => bad_request("Invalid job inputs"),
            SetError::Web(error) => error,
        }
    }
}

impl IntoResponse for SetError {
    fn into_response(self) -> Response {
        match self {
            Self::Invalid(message) => (
                StatusCode::BAD_REQUEST,
                [(header::CACHE_CONTROL, "no-store")],
                axum::Json(json!({"message":message})),
            )
                .into_response(),
            Self::Web(error) => error.into_response(),
        }
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Specification {
    #[serde(rename = "type")]
    pub(crate) kind: inputs::Kind,
    pub(crate) default: Value,
    pub(crate) description: Option<String>,
    pub(crate) options: Option<Vec<Value>>,
    pub(crate) regex: Option<String>,
}

impl Specification {
    fn validate(&self, name: &str, value: &Value) -> Result<Value> {
        let spec = inputs::Spec {
            kind: self.kind,
            options: self
                .options
                .as_ref()
                .map(|options| {
                    options
                        .iter()
                        .map(yaml_serde::to_value)
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?,
            regex: self.regex.clone(),
            ..inputs::Spec::default()
        };
        Ok(serde_json::to_value(inputs::validate_job_value(
            yaml_serde::to_value(value)?,
            name,
            &spec,
            "provided",
        )?)?)
    }
}

pub(super) fn definitions(mapping: Mapping) -> Result<Specifications> {
    ensure!(mapping.len() <= inputs::MAX_INPUTS, "too many job inputs");
    let mut specs = mapping
        .into_iter()
        .map(|(key, value)| {
            let inputs::Definition {
                name,
                spec,
                default,
            } = inputs::definition(key, value)?;
            ensure!(
                spec.rules.is_none(),
                "job input `{name}` does not support rules"
            );
            let default = default
                .filter(|value| !value.is_null())
                .with_context(|| format!("job input `{name}` must have a default value"))?;
            if let Some(options) = &spec.options {
                ensure!(
                    !matches!(spec.kind, inputs::Kind::Boolean)
                        && options.len() <= 50
                        && options.iter().all(|value| !value.is_null()),
                    "job input `{name}` has invalid options"
                );
            }
            inputs::validate_job_value(default.clone(), &name, &spec, "default")?;
            let default = serde_json::to_value(default)?;
            let options = spec
                .options
                .map(|options| {
                    options
                        .into_iter()
                        .map(serde_json::to_value)
                        .collect::<serde_json::Result<_>>()
                })
                .transpose()?;
            Ok((
                name,
                Specification {
                    kind: spec.kind,
                    default,
                    description: spec.description,
                    options,
                    regex: spec.regex,
                },
            ))
        })
        .collect::<Result<Specifications>>()?;
    // GitLab's JSONB object exposes keys in byte-length order, then byte order.
    specs.sort_by(|(left, _), (right, _)| (left.len(), left).cmp(&(right.len(), right)));
    Ok(specs)
}

pub(crate) async fn load(
    app: &App,
    db: &mut PgConnection,
    project: Uuid,
    job: i64,
) -> WebResult<(Specifications, Values)> {
    let (Json(specs), encrypted): (Json<Specifications>, Option<Vec<u8>>) = sqlx::query_as(
        "SELECT j.job_input_spec,j.job_input_values FROM ci_jobs j
         JOIN ci_pipelines p ON p.id=j.pipeline_id WHERE j.id=$1 AND p.project_id=$2",
    )
    .bind(job)
    .bind(project)
    .fetch_optional(db)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    let Some(encrypted) = encrypted else {
        return Ok((specs, Values::new()));
    };
    let clear = app
        .ci_key
        .open(project, KEY, Scope::JobInputs(job), &encrypted)
        .map_err(internal)?;
    Ok((specs, serde_json::from_str(&clear).map_err(internal)?))
}

async fn save(
    app: &App,
    db: &mut PgConnection,
    project: Uuid,
    job: i64,
    values: &Values,
) -> WebResult<()> {
    let clear = serde_json::to_string(values).map_err(internal)?;
    let encrypted = app
        .ci_key
        .seal(project, KEY, Scope::JobInputs(job), &clear)
        .map_err(internal)?;
    sqlx::query(
        "UPDATE ci_jobs j SET job_input_values=$3 FROM ci_pipelines p
                 WHERE j.id=$1 AND p.id=j.pipeline_id AND p.project_id=$2",
    )
    .bind(job)
    .bind(project)
    .bind(encrypted)
    .execute(db)
    .await
    .map_err(internal)?;
    Ok(())
}

pub(crate) async fn copy(
    app: &App,
    db: &mut PgConnection,
    project: Uuid,
    source: i64,
    target: i64,
) -> WebResult<()> {
    let (_, values) = load(app, db, project, source).await?;
    if !values.is_empty() {
        save(app, db, project, target, &values).await?;
    }
    Ok(())
}

pub(crate) async fn set(
    app: &App,
    db: &mut PgConnection,
    project: Uuid,
    job: i64,
    changes: Overrides,
) -> Result<(), SetError> {
    if changes.is_empty() {
        return Ok(());
    }
    let Overrides {
        values: changes,
        keep_defaults,
    } = changes;
    let (specs, _) = load(app, db, project, job).await?;
    let specs: BTreeMap<_, _> = specs.into_iter().collect();
    if changes.len() > inputs::MAX_INPUTS || changes.keys().any(|name| !inputs::valid_name(name)) {
        return Err(SetError::Invalid("Invalid job input names".into()));
    }
    let unknown: Vec<&str> = changes
        .keys()
        .filter(|name| !specs.contains_key(*name))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        let suffix = if unknown.len() == 1 { "" } else { "s" };
        return Err(SetError::Invalid(format!(
            "Unknown input{suffix}: {}",
            unknown.join(", ")
        )));
    }
    let mut overrides = Values::new();
    for (name, value) in changes {
        let spec = &specs[&name];
        if !keep_defaults && value == spec.default {
            continue;
        }
        if value.to_string().len() > MAX_VALUE_BYTES {
            return Err(SetError::Invalid(format!(
                "`{name}` input exceeds the maximum encoded size of 1024 bytes"
            )));
        }
        if !value.is_null() {
            spec.validate(&name, &value)
                .map_err(|error| SetError::Invalid(error.to_string()))?;
        }
        overrides.insert(name, value);
    }
    // An empty override set inherits the previously stored values when retrying.
    if !overrides.is_empty() {
        save(app, db, project, job, &overrides).await?;
    }
    Ok(())
}

pub(crate) async fn for_runner(
    app: &App,
    db: &mut PgConnection,
    project: Uuid,
    job: i64,
) -> WebResult<Vec<Value>> {
    let (specs, values) = load(app, db, project, job).await?;
    specs
        .into_iter()
        .map(|(name, spec)| {
            let value = values
                .get(&name)
                .filter(|value| !value.is_null())
                .unwrap_or(&spec.default);
            let content = spec.validate(&name, value).map_err(internal)?;
            Ok(json!({"key":name,"value":{"content":content,"type":spec.kind}}))
        })
        .collect()
}
