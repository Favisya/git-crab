use super::{super::Target, mobile, text};
use crate::{
    App,
    access::{Permission, WebError, WebResult, internal},
    push_access,
    repository::Repo,
    v4::ci_variables::VariableScope,
};
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgConnection;
use url::Url;

pub(super) const DIFFBLUE_FIELDS: [(&str, &str); 3] = [
    ("diffblue_license_key", "DIFFBLUE_LICENSE_KEY"),
    ("diffblue_access_token_name", "DIFFBLUE_ACCESS_TOKEN_NAME"),
    ("diffblue_access_token_secret", "DIFFBLUE_ACCESS_TOKEN"),
];

const ORDER: &[&str] = &["harbor", "apple-app-store", "google-play", "diffblue-cover"];

// Resolve at claim time. A queued job must not retain an old integration or a former grant.
pub(in crate::v4) async fn runner_variables(
    app: &App,
    db: &mut PgConnection,
    repo: &Repo,
    scope: VariableScope<'_>,
) -> WebResult<Vec<Value>> {
    let active = sqlx::query_scalar::<_, String>(
        "SELECT slug FROM integration_sources($1,NULL) WHERE active AND slug=ANY($2) ORDER BY array_position($2,slug)"
    ).bind(repo.id).bind(ORDER).fetch_all(&mut *db).await.map_err(internal)?;
    if active.is_empty() {
        return Ok(Vec::new());
    }
    let permission =
        match push_access::lock_membership(db, repo.id, &repo.actor, Permission::Manage).await {
            Ok(role) if role >= Permission::Write => role,
            Ok(_) | Err(WebError(StatusCode::FORBIDDEN | StatusCode::NOT_FOUND, _)) => {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };
    let target = Target {
        project: Some(repo.id),
        group: None,
    };
    let protected = active
        .iter()
        .any(|slug| matches!(slug.as_str(), "apple-app-store" | "google-play"))
        && scope.protected(repo, permission).await?;
    let mut variables = Vec::new();
    for slug in active {
        target.lock(db, &slug).await?;
        let Some(setting) = target.lookup(db, &slug).await?.filter(|s| s.active) else {
            continue;
        };
        let properties = setting.decrypt(&app.ci_key)?;
        match slug.as_str() {
            "harbor" => variables.extend(harbor(&properties)?),
            "apple-app-store" | "google-play" => {
                variables.extend(mobile::variables(&slug, &properties, protected)?)
            }
            "diffblue-cover" => {
                for (field, key) in DIFFBLUE_FIELDS {
                    let value = text(&properties, field)
                        .ok_or_else(|| internal("missing Diffblue setting"))?;
                    variables.push(json!({"key":key,"value":value,"public":false,"masked":true}));
                }
            }
            _ => unreachable!(),
        }
    }
    Ok(variables)
}

fn harbor(props: &Value) -> WebResult<Vec<Value>> {
    let get = |field| text(props, field).ok_or_else(|| internal("missing Harbor setting"));
    let raw = get("url")?;
    let url = Url::parse(raw).map_err(internal)?;
    let host = url
        .host_str()
        .ok_or_else(|| internal("missing Harbor hostname"))?;
    let (_, address) = raw
        .split_once("://")
        .ok_or_else(|| internal("missing Harbor scheme"))?;
    let username = get("username")?;
    // Runner expands dollar signs in non-raw variables. Preserve Harbor's robot prefix.
    let username = if let Some(name) = username.strip_prefix("robot$") {
        format!("robot$${name}")
    } else {
        username.to_owned()
    };
    let mut vars = Vec::new();
    for (key, value) in [
        ("HARBOR_URL", raw),
        ("HARBOR_HOST", host),
        ("HARBOR_OCI", &format!("oci://{address}")),
        ("HARBOR_PROJECT", get("project_name")?),
        ("HARBOR_USERNAME", &username),
    ] {
        vars.push(json!({"key":key,"value":value,"public":true,"masked":false}));
    }
    vars.push(
        json!({"key":"HARBOR_PASSWORD","value":get("password")?,"public":false,"masked":true}),
    );
    Ok(vars)
}
