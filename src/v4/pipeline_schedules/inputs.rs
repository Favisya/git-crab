use super::{Schedule, bad_request};
use crate::{
    App,
    access::{WebResult, internal},
    ci::secrets::{Key, Scope},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use std::collections::HashSet;
use uuid::Uuid;

const MAX_INPUTS: usize = 20;
const MAX_VALUE_BYTES: usize = 1024;

#[derive(Deserialize)]
pub(in crate::v4) struct Change {
    pub(in crate::v4) name: String,
    pub(in crate::v4) value: Option<Value>,
    #[serde(default)]
    pub(in crate::v4) destroy: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::v4) struct Entry {
    pub(in crate::v4) name: String,
    pub(in crate::v4) value: Value,
}

pub(super) fn read(key: &Key, project: Uuid, row: &Schedule) -> WebResult<Vec<Entry>> {
    let Some(ciphertext) = &row.encrypted_inputs else {
        return Ok(Vec::new());
    };
    let serialized = key
        .open(project, "", Scope::ScheduleInputs(row.id), ciphertext)
        .map_err(internal)?;
    serde_json::from_str(&serialized).map_err(internal)
}

pub(super) fn arguments(
    app: &App,
    project: Uuid,
    row: &Schedule,
) -> WebResult<yaml_serde::Mapping> {
    read(&app.ci_key, project, row)?
        .into_iter()
        .map(|entry| {
            Ok((
                yaml_serde::Value::String(entry.name),
                yaml_serde::to_value(entry.value).map_err(internal)?,
            ))
        })
        .collect()
}

pub(super) async fn save(
    key: &Key,
    db: &mut PgConnection,
    project: Uuid,
    row: &Schedule,
    changes: Option<Vec<Change>>,
    create: bool,
) -> WebResult<()> {
    let Some(changes) = changes.filter(|changes| !changes.is_empty()) else {
        return Ok(());
    };
    let mut entries = read(key, project, row)?;
    let existing: HashSet<_> = entries.iter().map(|entry| entry.name.clone()).collect();
    let mut new_names = HashSet::new();
    let mut deleted = HashSet::new();
    for change in changes {
        if change.name.trim().is_empty()
            || change.name.chars().count() > 255
            || change.name.contains('\0')
            || (create && change.destroy)
        {
            return Err(bad_request(
                "Missing or invalid pipeline schedule input name",
            ));
        }
        if change.destroy {
            if existing.contains(&change.name) {
                entries.retain(|entry| entry.name != change.name);
                deleted.insert(change.name);
            }
            continue;
        }
        if !existing.contains(&change.name) && !new_names.insert(change.name.clone()) {
            return Err(bad_request("Duplicate pipeline schedule input name"));
        }
        let value = change
            .value
            .filter(|value| {
                value.is_string() || value.is_array() || value.is_number() || value.is_boolean()
            })
            .ok_or_else(|| bad_request("Invalid pipeline schedule input value"))?;
        // The CE REST schedule endpoint accepts scalar numbers and booleans as strings.
        // The YAML input declaration coerces them when the schedule starts a pipeline.
        let value = match value {
            Value::Number(_) | Value::Bool(_) => Value::String(value.to_string()),
            value => value,
        };
        if serde_json::to_string(&value).map_err(internal)?.len() > MAX_VALUE_BYTES {
            return Err(bad_request(
                "Pipeline schedule input exceeds maximum serialized size",
            ));
        }
        let entry = Entry {
            name: change.name,
            value,
        };
        if let Some(previous) = entries.iter_mut().find(|item| item.name == entry.name) {
            *previous = entry;
        } else if !deleted.contains(&entry.name) {
            entries.push(entry);
        }
    }
    if entries.len() > MAX_INPUTS {
        return Err(bad_request(
            "Pipeline schedule inputs exceed the limit of 20",
        ));
    }
    let ciphertext = if entries.is_empty() {
        None
    } else {
        let serialized = serde_json::to_string(&entries).map_err(internal)?;
        Some(
            key.seal(project, "", Scope::ScheduleInputs(row.id), &serialized)
                .map_err(internal)?,
        )
    };
    sqlx::query(
        "UPDATE ci_pipeline_schedules SET encrypted_inputs=$3 WHERE project_id=$1 AND id=$2",
    )
    .bind(project)
    .bind(row.id)
    .bind(ciphertext)
    .execute(db)
    .await
    .map_err(internal)?;
    Ok(())
}
