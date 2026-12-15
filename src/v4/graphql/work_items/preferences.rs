use super::{WorkItemSort, WorkItemsTypeId};
use crate::{
    access::{authenticated_v4, internal, lock_token},
    v4::{
        VISIBLE_PROJECTS, find_from,
        graphql::{ApiRequest, graphql_error},
    },
};
use async_graphql::{
    Context, Error, ID, InputObject, InputType, Name, Result, SimpleObject, Value,
};
use serde_json::Value as Json;
use std::collections::BTreeSet;

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct UserPreferences {
    work_items_display_settings: Option<Json>,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct WorkItemTypesUserPreference {
    display_settings: Option<Json>,
    sort: Option<WorkItemSort>,
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct WorkItemUserPreferenceUpdateInput {
    namespace_path: ID,
    work_item_type_id: Option<WorkItemsTypeId>,
    display_settings: Option<Json>,
    sort: Option<WorkItemSort>,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct WorkItemUserPreferenceUpdatePayload {
    user_preferences: Option<WorkItemTypesUserPreference>,
    client_mutation_id: Option<String>,
    errors: Vec<String>,
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct UserPreferencesUpdateInput {
    work_items_display_settings: Option<Json>,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct UserPreferencesUpdatePayload {
    user_preferences: UserPreferences,
    client_mutation_id: Option<String>,
    errors: Vec<String>,
}

pub(in crate::v4::graphql) async fn user_preferences(
    ctx: &Context<'_>,
    user: &str,
) -> Result<Option<UserPreferences>> {
    let request = ctx.data::<ApiRequest>()?;
    if user != request.actor || user.is_empty() {
        return Ok(None);
    }
    let display_settings: Option<Json> = sqlx::query_scalar(
        "SELECT display_settings FROM work_item_user_preferences WHERE username=$1",
    )
    .bind(user)
    .fetch_optional(&request.app.db)
    .await
    .map_err(internal)
    .map_err(graphql_error)?;
    Ok(Some(UserPreferences {
        work_items_display_settings: Some(
            display_settings.unwrap_or_else(|| Json::Object(Default::default())),
        ),
    }))
}

pub(in crate::v4::graphql) async fn project_preferences(
    ctx: &Context<'_>,
    user: &str,
    namespace: ID,
    item_type: Option<WorkItemsTypeId>,
) -> Result<Option<WorkItemTypesUserPreference>> {
    let request = ctx.data::<ApiRequest>()?;
    if user != request.actor || user.is_empty() {
        return Ok(None);
    }
    let project = match find_from(&request.app, user, &namespace, VISIBLE_PROJECTS).await {
        Ok(project) => project,
        Err(error) => {
            ctx.add_error(ctx.set_error_path(graphql_error(error).into_server_error(ctx.item.pos)));
            return Ok(None);
        }
    };
    let row: Option<(Option<Json>, Option<String>)> = sqlx::query_as(
        "SELECT display_settings,sort FROM work_item_project_preferences
         WHERE username=$1 AND project_id=$2 AND work_item_type_id=$3",
    )
    .bind(user)
    .bind(project.id)
    .bind(item_type.map_or(0, |id| id.0))
    .fetch_optional(&request.app.db)
    .await
    .map_err(internal)
    .map_err(graphql_error)?;
    row.map(preference).transpose()
}

pub(in crate::v4::graphql) async fn update_project(
    ctx: &Context<'_>,
    input: WorkItemUserPreferenceUpdateInput,
) -> Result<WorkItemUserPreferenceUpdatePayload> {
    let request = ctx.data::<ApiRequest>()?;
    let (actor, token) = authenticated_v4(&request.app.db, &request.headers)
        .await
        .map_err(graphql_error)?;
    let project = find_from(
        &request.app,
        &actor,
        &input.namespace_path,
        VISIBLE_PROJECTS,
    )
    .await
    .map_err(graphql_error)?;
    let item_type = input.work_item_type_id.map_or(0, |id| id.0);
    if item_type != 0
        && !crate::v4::work_items::TYPES
            .iter()
            .any(|(_, id, _)| *id == item_type)
    {
        return Err(Error::new("Unknown work item type"));
    }
    if let Some(settings) = &input.display_settings
        && !valid_project_settings(settings)
    {
        return Ok(WorkItemUserPreferenceUpdatePayload {
            user_preferences: None,
            client_mutation_id: input.client_mutation_id,
            errors: vec!["Invalid display settings".to_owned()],
        });
    }
    let sort = input.sort.map(sort_name);
    let mut tx = request
        .app
        .db
        .begin()
        .await
        .map_err(internal)
        .map_err(graphql_error)?;
    lock_token(&mut tx, &actor, &token)
        .await
        .map_err(graphql_error)?;
    let row = sqlx::query_as(
        "INSERT INTO work_item_project_preferences(username,project_id,work_item_type_id,display_settings,sort)
           VALUES($1,$2,$3,$4,$5)
         ON CONFLICT(username,project_id,work_item_type_id) DO UPDATE SET
           display_settings=coalesce(excluded.display_settings,work_item_project_preferences.display_settings),
           sort=coalesce(excluded.sort,work_item_project_preferences.sort)
         RETURNING display_settings,sort",
    ).bind(&actor).bind(project.id).bind(item_type).bind(input.display_settings).bind(sort)
        .fetch_one(&mut *tx).await.map_err(internal).map_err(graphql_error)?;
    tx.commit().await.map_err(internal).map_err(graphql_error)?;
    Ok(WorkItemUserPreferenceUpdatePayload {
        user_preferences: Some(preference(row)?),
        client_mutation_id: input.client_mutation_id,
        errors: Vec::new(),
    })
}

pub(in crate::v4::graphql) async fn update_user(
    ctx: &Context<'_>,
    input: UserPreferencesUpdateInput,
) -> Result<UserPreferencesUpdatePayload> {
    let request = ctx.data::<ApiRequest>()?;
    let (actor, token) = authenticated_v4(&request.app.db, &request.headers)
        .await
        .map_err(graphql_error)?;
    let settings = input
        .work_items_display_settings
        .ok_or_else(|| Error::new("Display settings are required"))?;
    let valid = settings.as_object().is_some_and(|settings| {
        settings.len() == 1
            && settings
                .get("shouldOpenItemsInSidePanel")
                .is_some_and(Json::is_boolean)
    });
    if !valid {
        return Err(Error::new("Invalid display settings"));
    }
    let mut tx = request
        .app
        .db
        .begin()
        .await
        .map_err(internal)
        .map_err(graphql_error)?;
    lock_token(&mut tx, &actor, &token)
        .await
        .map_err(graphql_error)?;
    sqlx::query(
        "INSERT INTO work_item_user_preferences(username,display_settings) VALUES($1,$2)
         ON CONFLICT(username) DO UPDATE SET display_settings=excluded.display_settings",
    )
    .bind(&actor)
    .bind(&settings)
    .execute(&mut *tx)
    .await
    .map_err(internal)
    .map_err(graphql_error)?;
    tx.commit().await.map_err(internal).map_err(graphql_error)?;
    Ok(UserPreferencesUpdatePayload {
        user_preferences: UserPreferences {
            work_items_display_settings: Some(settings),
        },
        client_mutation_id: input.client_mutation_id,
        errors: Vec::new(),
    })
}

fn preference(
    (display_settings, sort): (Option<Json>, Option<String>),
) -> Result<WorkItemTypesUserPreference> {
    let sort = sort.map(stored_sort).transpose()?;
    Ok(WorkItemTypesUserPreference {
        display_settings,
        sort,
    })
}

pub(super) fn sort_name(sort: WorkItemSort) -> String {
    match sort.to_value() {
        Value::Enum(name) => name.to_string(),
        _ => unreachable!("work item sort is a GraphQL enum"),
    }
}

pub(super) fn stored_sort(name: String) -> Result<WorkItemSort> {
    WorkItemSort::parse(Some(Value::Enum(Name::new(name))))
        .map_err(|_| Error::new("Invalid stored work item sort"))
}

pub(super) fn valid_project_settings(settings: &Json) -> bool {
    let Some(fields) = settings.as_object() else {
        return false;
    };
    settings.to_string().len() <= 8192
        && fields.iter().all(|(key, value)| match key.as_str() {
            "hiddenMetadataKeys" | "collapsedGroups" | "visibleGroups" | "groupOrder"
            | "tableColumnOrder" => {
                if key == "visibleGroups" && value.is_null() {
                    return true;
                }
                value.as_array().is_some_and(|values| {
                    if values.len() > 100 {
                        return false;
                    }
                    let mut unique = BTreeSet::new();
                    values.iter().all(|value| {
                        value.as_str().is_some_and(|value| {
                            value.chars().count() <= 256 && unique.insert(value)
                        })
                    })
                })
            }
            "showEmptyGroups" => value.is_boolean(),
            "groupSort" => matches!(value.as_str(), Some("asc" | "desc" | "manual")),
            "viewMode" => matches!(value.as_str(), Some("list" | "board" | "table")),
            _ => false,
        })
}
