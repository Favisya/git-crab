pub(super) mod feeds;
mod stock_pat;

use crate::{
    App,
    access::{
        PERSONAL_TOKEN_SCOPES, WebError, WebResult, granular::PERMISSIONS, internal, missing,
    },
    sessions::{authenticate_browser, redirect_to_login},
    web::{accepts_html, auxiliary_page, escape},
};
use axum::{
    extract::{OriginalUri, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use chrono::{Days, Utc};

pub(super) const INDEX: &str = "/-/user_settings/personal_access_tokens";
pub(super) const NEW: &str = "/-/user_settings/personal_access_tokens/legacy/new";
pub(super) const GRANULAR_NEW: &str = "/-/user_settings/personal_access_tokens/granular/new";
pub(super) const SCRIPT: &str = "/assets/personal-access-tokens.js";
const ASSETS: &str = concat!(
    r#"<link rel="stylesheet" href="/assets/gitlab-ui/style.css">"#,
    r#"<link rel="stylesheet" href="/assets/dashboard.css">"#,
    r#"<script defer src="/assets/personal-access-tokens.js"></script>"#,
);

pub(super) async fn script() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        include_str!("../../../web/settings/personal_access_tokens.js"),
    )
}

pub(super) async fn page(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> WebResult<Response> {
    let (owner, _) = match authenticate_browser(&app.db, &headers).await {
        Ok(actor) => actor,
        Err(WebError(StatusCode::UNAUTHORIZED, _)) if accepts_html(&headers) => {
            return Ok(redirect_to_login(&app, &uri));
        }
        Err(error) => return Err(error),
    };
    if app
        .stock_ce_assets
        .as_deref()
        .is_some_and(crate::stock_ce_assets::Assets::has_profile)
    {
        return stock_pat::page(&app, &headers, uri, &owner).await;
    }
    let (title, body) = if matches!(uri.path(), NEW | GRANULAR_NEW) {
        let today = Utc::now().date_naive();
        let fine_grained = uri.path() == GRANULAR_NEW;
        let (title, description, form_id, label, scope_fields) = if fine_grained {
            (
                "Generate fine-grained token",
                "Choose which groups, projects and resources this token can access.",
                "js-create-granular-token-app",
                "Name",
                granular_fields(&app, &owner).await?,
            )
        } else {
            let scopes = PERSONAL_TOKEN_SCOPES.iter().map(|scope| {
                format!(r#"<label class="gl-flex gl-items-center gl-gap-2"><input name="scopes" type="checkbox" value="{scope}"> {scope}</label>"#)
            }).collect::<String>();
            (
                "Generate legacy token",
                "Legacy personal access tokens are scoped to all groups and projects with broad permissions to resources.",
                "js-create-legacy-token-app",
                "Token name",
                format!(
                    r#"<fieldset class="form-group"><legend class="col-form-label">Select scopes</legend>{scopes}</fieldset>"#
                ),
            )
        };
        (
            title,
            format!(
                include_str!("../../../web/settings/personal_access_token_new.html"),
                tomorrow = today + Days::new(1),
                expiry = today + Days::new(365),
                title = title,
                description = description,
                form_id = form_id,
                label = label,
                scope_fields = scope_fields,
            ),
        )
    } else {
        if uri.query().is_none() {
            return Ok(
                Redirect::temporary(&format!("{INDEX}?state=active&sort=expires_asc"))
                    .into_response(),
            );
        }
        let id: i64 = sqlx::query_scalar("SELECT api_id FROM accounts WHERE username=$1")
            .bind(owner)
            .fetch_optional(&app.db)
            .await
            .map_err(internal)?
            .ok_or_else(missing)?;
        (
            "Personal access tokens",
            format!(
                include_str!("../../../web/settings/personal_access_tokens.html"),
                id = id
            ),
        )
    };
    Ok(auxiliary_page(&headers, title, &body, false, ASSETS))
}

async fn granular_fields(app: &App, owner: &str) -> WebResult<String> {
    let resources: Vec<(String, i64, String)> = sqlx::query_as(
        "SELECT 'Project',p.api_id,n.full_path||'/'||p.name FROM project_membership p
            JOIN namespaces n ON n.id=p.namespace_id WHERE p.actor=$1
         UNION ALL SELECT 'Group',n.id,n.full_path FROM namespaces n
            JOIN namespace_membership a ON a.namespace_id=n.id WHERE a.actor=$1 AND n.kind='group'
         ORDER BY 1,3",
    )
    .bind(owner)
    .fetch_all(&app.db)
    .await
    .map_err(internal)?;
    let resource_options = resources
        .into_iter()
        .map(|(kind, id, path)| {
            let path = escape(&path);
            format!(r#"<option value="gid://gitlab/{kind}/{id}">{path} ({kind})</option>"#)
        })
        .collect::<String>();
    let permission_options = PERMISSIONS
        .iter()
        .map(|permission| {
            format!(
                r#"<option value="{}">{}</option>"#,
                permission.name, permission.description
            )
        })
        .collect::<String>();
    Ok(format!(
        include_str!("../../../web/settings/personal_access_token_granular.html"),
        resource_options = resource_options,
        permission_options = permission_options
    ))
}
