use super::{groups, issues};
use crate::{
    App,
    access::{self, Permission, WebError, WebResult, internal},
};
use axum::{
    Router,
    http::{HeaderMap, Method, StatusCode, Uri},
};
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

mod deploy;
mod resource;

#[derive(Clone, Copy)]
struct Scope {
    project: Option<Uuid>,
    group: Option<i64>,
    api_id: i64,
    level: i32,
    external: Option<bool>,
}

pub(super) fn routes() -> Router<App> {
    deploy::routes().merge(resource::routes())
}

async fn context(
    app: &App,
    method: &Method,
    headers: &HeaderMap,
    uri: &Uri,
    id: &str,
) -> WebResult<(Scope, Transaction<'static, Postgres>)> {
    let (actor, digest) = access::authenticated_v4(&app.db, headers).await?;
    let mut tx = app.db.begin().await.map_err(internal)?;
    let write = !matches!(*method, Method::GET | Method::HEAD);
    if write {
        groups::lock_shared(&mut tx).await?;
        access::lock_token(&mut tx, &actor, &digest).await?;
    }
    let (bot, external): (bool, Option<bool>) =
        sqlx::query_as("SELECT resource_bot,external FROM accounts WHERE username=$1")
            .bind(&actor)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    if bot {
        return Err(ROLE_DENIED);
    }
    let scope = if uri.path().starts_with("/api/v4/groups/") {
        let group = groups::planning(&mut tx, &actor, id).await?;
        if group.access_level < i32::from(Permission::Manage.level()) || (write && group.archived) {
            return Err(issues::forbidden());
        }
        Scope {
            project: None,
            group: Some(group.id),
            api_id: group.id,
            level: group.access_level,
            external,
        }
    } else {
        let project =
            super::find_from_connection(&mut *tx, &actor, id, super::VISIBLE_PROJECTS).await?;
        let permission = Permission::from_role(&project.role)?;
        let permission = if write {
            crate::push_access::lock_membership(&mut tx, project.id, &actor, permission).await?
        } else {
            permission
        };
        if permission < Permission::Maintain {
            return Err(issues::forbidden());
        }
        if write {
            super::lifecycle::writable(&mut tx, project.id).await?;
        }
        Scope {
            project: Some(project.id),
            group: None,
            api_id: project.api_id,
            level: i32::from(permission.level()),
            external,
        }
    };
    Ok((scope, tx))
}

pub(super) async fn bot_account(db: &mut PgConnection, actor: &str) -> WebResult<bool> {
    Ok(
        sqlx::query_scalar("SELECT resource_bot FROM accounts WHERE username=$1")
            .bind(actor)
            .fetch_optional(db)
            .await
            .map_err(internal)?
            .unwrap_or(false),
    )
}

const NO_STORE: [(axum::http::HeaderName, &str); 1] =
    [(axum::http::header::CACHE_CONTROL, "no-store")];
pub(super) const ROLE_DENIED: WebError = WebError(
    StatusCode::FORBIDDEN,
    "Resource credentials are not allowed for this operation",
);
