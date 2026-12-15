use super::auth::{self, Grant};
use crate::{
    App,
    access::{Permission, WebError, WebResult, authenticated_v4, internal, missing},
    v4::{bad_request, input::Input},
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, patch},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

const RULES: &str = "/projects/{id}/packages/protection/rules";

pub(super) fn routes() -> Router<App> {
    Router::new().route(RULES, get(list).post(create)).route(
        "/projects/{id}/packages/protection/rules/{rule}",
        patch(update).delete(remove),
    )
}

#[derive(Clone, Copy, Deserialize, Serialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[repr(i16)]
enum Role {
    Maintainer = 40,
    Owner = 50,
    Admin = 60,
}

#[derive(FromRow)]
struct Rule {
    id: i64,
    package_type: String,
    package_name_pattern: String,
    minimum_access_level_for_push: Option<Role>,
    minimum_access_level_for_delete: Option<Role>,
}

#[derive(Deserialize)]
struct Settings {
    package_type: Option<String>,
    package_name_pattern: Option<String>,
    #[serde(default, deserialize_with = "crate::v4::present")]
    minimum_access_level_for_push: Option<Option<Role>>,
    #[serde(default, deserialize_with = "crate::v4::present")]
    minimum_access_level_for_delete: Option<Option<Role>>,
}

impl Rule {
    fn entity(self, project: i64, delete_enabled: bool) -> Value {
        json!({
            "id": self.id, "project_id": project, "package_type": self.package_type,
            "package_name_pattern": self.package_name_pattern,
            "minimum_access_level_for_push": self.minimum_access_level_for_push,
            "minimum_access_level_for_delete": if delete_enabled { self.minimum_access_level_for_delete } else { None },
        })
    }

    fn apply(&mut self, settings: Settings, delete_enabled: bool) -> WebResult<()> {
        if matches!(
            settings.minimum_access_level_for_delete,
            Some(Some(Role::Maintainer))
        ) {
            return Err(bad_request("Minimum access level for delete is invalid"));
        }
        if let Some(kind) = settings.package_type {
            if !matches!(
                kind.as_str(),
                "cargo"
                    | "conan"
                    | "generic"
                    | "helm"
                    | "maven"
                    | "npm"
                    | "nuget"
                    | "pypi"
                    | "rubygems"
                    | "terraform_module"
            ) {
                return Err(bad_request("Package type is invalid"));
            }
            self.package_type = kind;
        }
        if let Some(pattern) = settings.package_name_pattern {
            self.package_name_pattern = pattern;
        }
        if !valid_pattern(&self.package_type, &self.package_name_pattern) {
            return Err(WebError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Package name pattern is invalid",
            ));
        }
        if let Some(push) = settings.minimum_access_level_for_push {
            self.minimum_access_level_for_push = push;
        }
        if delete_enabled && let Some(delete) = settings.minimum_access_level_for_delete {
            self.minimum_access_level_for_delete = delete;
        }
        if self.minimum_access_level_for_push.is_none()
            && self.minimum_access_level_for_delete.is_none()
        {
            return Err(WebError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "A rule must have a minimum access role for push or delete",
            ));
        }
        Ok(())
    }
}

fn valid_pattern(kind: &str, pattern: &str) -> bool {
    if pattern.trim().is_empty()
        || pattern.chars().count() > 255
        || pattern.chars().any(char::is_control)
    {
        return false;
    }
    let npm_name = |name: &str| {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-+._*".contains(&byte))
    };
    let terraform_part = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-*".contains(&byte)
            })
    };
    match kind {
        "npm" => match pattern.strip_prefix('@') {
            Some(scoped) => scoped.split_once('/').is_some_and(|(scope, name)| {
                // A protection pattern can target a scope that is not a local group.
                !scope.is_empty()
                    && !scope.starts_with('-')
                    && !scope.ends_with('.')
                    && !scope.ends_with(".git")
                    && !scope.ends_with(".atom")
                    && scope
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
                    && npm_name(name)
            }),
            None => npm_name(pattern),
        },
        "pypi" => pattern
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-+._*/@".contains(&byte)),
        "terraform_module" => {
            pattern == "*"
                || pattern
                    .split_once('/')
                    .is_some_and(|(name, system)| terraform_part(name) && terraform_part(system))
        }
        _ => true,
    }
}

async fn protect_config(db: &mut PgConnection, project: Uuid, edit: bool) -> WebResult<()> {
    let statement = if edit {
        "SELECT pg_advisory_xact_lock(hashtextextended($1::uuid::text,252))"
    } else {
        "SELECT pg_advisory_xact_lock_shared(hashtextextended($1::uuid::text,252))"
    };
    sqlx::query(statement)
        .bind(project)
        .execute(db)
        .await
        .map_err(internal)?;
    Ok(())
}

pub(super) async fn check_push(
    _app: &App,
    access: &mut Grant,
    kind: &str,
    name: &str,
) -> WebResult<()> {
    if rule_blocks(access, kind, name, false).await? {
        return Err(WebError(StatusCode::FORBIDDEN, "Package protected."));
    }
    Ok(())
}

pub(super) async fn check_delete(
    app: &App,
    access: &mut Grant,
    kind: &str,
    name: &str,
) -> WebResult<()> {
    if app.package_delete_protection && rule_blocks(access, kind, name, true).await? {
        return Err(WebError(
            StatusCode::FORBIDDEN,
            "Package is deletion protected.",
        ));
    }
    Ok(())
}

async fn rule_blocks(access: &mut Grant, kind: &str, name: &str, delete: bool) -> WebResult<bool> {
    protect_config(&mut access.tx, access.project.id, false).await?;
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM package_protection_rules r
         WHERE r.project_id=$1 AND r.package_type=$2
           AND $3 ILIKE replace(replace(replace(r.package_name_pattern, '%',chr(92)||'%'),'_',chr(92)||'_'),'*','%')
           AND ($5='' OR (CASE WHEN $6 THEN r.minimum_access_level_for_delete ELSE r.minimum_access_level_for_push END)>$4))
         AND NOT EXISTS(SELECT FROM accounts WHERE instance_admin AND username=$5)",
    )
    .bind(access.project.id).bind(kind).bind(name)
    .bind(i16::from(access.role.map_or(0, Permission::level))).bind(&access.actor).bind(delete)
    .fetch_one(&mut *access.tx).await.map_err(internal)
}

async fn manage(app: &App, headers: &HeaderMap, project: &str, edit: bool) -> WebResult<Grant> {
    authenticated_v4(&app.db, headers).await?;
    let mut access = auth::grant(app, headers, project, Permission::Maintain).await?;
    protect_config(&mut access.tx, access.project.id, edit).await?;
    Ok(access)
}

async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Path(project): Path<String>,
) -> WebResult<Json<Vec<Value>>> {
    let mut access = manage(&app, &headers, &project, false).await?;
    let rules: Vec<Rule> =
        sqlx::query_as("SELECT * FROM package_protection_rules WHERE project_id=$1 ORDER BY id")
            .bind(access.project.id)
            .fetch_all(&mut *access.tx)
            .await
            .map_err(internal)?;
    access.tx.commit().await.map_err(internal)?;
    Ok(Json(
        rules
            .into_iter()
            .map(|rule| rule.entity(access.project.api_id, app.package_delete_protection))
            .collect(),
    ))
}

async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Path(project): Path<String>,
    Input(settings): Input<Settings>,
) -> WebResult<(StatusCode, Json<Value>)> {
    let mut access = manage(&app, &headers, &project, true).await?;
    if settings.package_type.is_none()
        || settings.package_name_pattern.is_none()
        || (settings.minimum_access_level_for_push.is_none()
            && settings.minimum_access_level_for_delete.is_none())
    {
        return Err(bad_request(
            "Package type, name pattern and a minimum access level are required",
        ));
    }
    let mut rule = Rule {
        id: 0,
        package_type: String::new(),
        package_name_pattern: String::new(),
        minimum_access_level_for_push: None,
        minimum_access_level_for_delete: None,
    };
    rule.apply(settings, app.package_delete_protection)?;
    let stored: Rule = sqlx::query_as("INSERT INTO package_protection_rules(project_id,package_type,package_name_pattern,
            minimum_access_level_for_push,minimum_access_level_for_delete) VALUES($1,$2,$3,$4,$5) RETURNING *")
        .bind(access.project.id).bind(rule.package_type).bind(rule.package_name_pattern).bind(rule.minimum_access_level_for_push)
        .bind(rule.minimum_access_level_for_delete).fetch_one(&mut *access.tx).await.map_err(save_error)?;
    access.tx.commit().await.map_err(internal)?;
    Ok((
        StatusCode::CREATED,
        Json(stored.entity(access.project.api_id, app.package_delete_protection)),
    ))
}

async fn update(
    State(app): State<App>,
    headers: HeaderMap,
    Path((project, id)): Path<(String, i64)>,
    Input(settings): Input<Settings>,
) -> WebResult<Json<Value>> {
    let mut access = manage(&app, &headers, &project, true).await?;
    let mut rule: Rule =
        sqlx::query_as("SELECT * FROM package_protection_rules WHERE project_id=$1 AND id=$2")
            .bind(access.project.id)
            .bind(id)
            .fetch_optional(&mut *access.tx)
            .await
            .map_err(internal)?
            .ok_or_else(missing)?;
    rule.apply(settings, app.package_delete_protection)?;
    sqlx::query(
        "UPDATE package_protection_rules SET package_type=$2,package_name_pattern=$3,
            minimum_access_level_for_push=$4,minimum_access_level_for_delete=$5 WHERE id=$1",
    )
    .bind(rule.id)
    .bind(&rule.package_type)
    .bind(&rule.package_name_pattern)
    .bind(rule.minimum_access_level_for_push)
    .bind(rule.minimum_access_level_for_delete)
    .execute(&mut *access.tx)
    .await
    .map_err(save_error)?;
    access.tx.commit().await.map_err(internal)?;
    Ok(Json(rule.entity(
        access.project.api_id,
        app.package_delete_protection,
    )))
}

async fn remove(
    State(app): State<App>,
    headers: HeaderMap,
    Path((project, id)): Path<(String, i64)>,
) -> WebResult<StatusCode> {
    let mut access = manage(&app, &headers, &project, true).await?;
    let deleted = sqlx::query("DELETE FROM package_protection_rules WHERE project_id=$1 AND id=$2")
        .bind(access.project.id)
        .bind(id)
        .execute(&mut *access.tx)
        .await
        .map_err(internal)?;
    if deleted.rows_affected() == 0 {
        return Err(missing());
    }
    access.tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

fn save_error(error: sqlx::Error) -> WebError {
    if error
        .as_database_error()
        .is_some_and(sqlx::error::DatabaseError::is_unique_violation)
    {
        WebError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Package name pattern has already been taken",
        )
    } else {
        internal(error)
    }
}

#[test]
fn npm_protection_allows_namespace_format_and_only_wildcards_in_the_name() {
    for pattern in ["@ScopeName/*", "@.scope-name/pkg", "@org/pkg-*"] {
        assert!(valid_pattern("npm", pattern), "{pattern}");
    }
    assert!(valid_pattern("npm", &format!("@{}/*", "a".repeat(85))));
    for pattern in [
        "@a*/pkg",
        "@scope.git/fix*",
        "@org.atom/pkg",
        "@org./pkg",
        "@-org/pkg",
        "@/pkg",
    ] {
        assert!(!valid_pattern("npm", pattern), "{pattern}");
    }
}
