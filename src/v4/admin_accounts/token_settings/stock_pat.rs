use super::{GRANULAR_NEW, INDEX, NEW, feeds};
use crate::{
    App,
    access::{PERSONAL_TOKEN_SCOPES, WebResult},
    web::{escape, stock_settings},
};
use axum::{
    http::{HeaderMap, Uri},
    response::{IntoResponse, Redirect, Response},
};
use chrono::{Days, Utc};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const STOCK_DEPS: &str = include_str!("../../../../web/settings/stock_pat_entry_assets.html");

pub(super) async fn page(
    app: &App,
    headers: &HeaderMap,
    uri: Uri,
    owner: &str,
) -> WebResult<Response> {
    let (mount, screen) = match uri.path() {
        GRANULAR_NEW => ("js-create-granular-token-app", stock_settings::PAT_GRANULAR),
        NEW => ("js-create-legacy-token-app", stock_settings::PAT_LEGACY),
        _ => ("js-personal-access-token-app", stock_settings::PAT),
    };
    let params: BTreeMap<_, _> = uri.query().map_or_else(BTreeMap::new, |query| {
        url::form_urlencoded::parse(query.as_bytes()).collect()
    });
    if uri.path() == INDEX {
        if params.contains_key("scopes") {
            return Ok(
                Redirect::temporary(&format!("{NEW}?{}", uri.query().unwrap_or_default()))
                    .into_response(),
            );
        }
        if params.is_empty() {
            return Ok(
                Redirect::temporary(&format!("{INDEX}?state=active&sort=expires_asc"))
                    .into_response(),
            );
        }
    }
    let today = Utc::now().date_naive();
    let scopes = escape(&scope_options().to_string());
    let selected = escape(
        &json!(params.get("scopes").map_or_else(Vec::new, |value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|scope| PERSONAL_TOKEN_SCOPES.contains(scope))
                .collect()
        }))
        .to_string(),
    );
    let initial_name = escape(params.get("name").map_or("", |value| value));
    let description = escape(params.get("description").map_or("", |value| value));
    let feeds = if uri.path() == INDEX {
        let data = escape(&json!({
            "feed_token":{"enabled":true,"token":feeds::token(&app.db,owner).await?,"reset_path":feeds::RESET},
            "incoming_email_token":{"enabled":false},
            "static_object_token":{"enabled":false}
        }).to_string());
        format!(r#"<div id="js-tokens-app" data-tokens-data="{data}"></div>"#)
    } else {
        String::new()
    };
    let content = format!(
        r#"<div class="profile-settings"><div id="{mount}"
          data-access-token-available-scopes="{scopes}" data-access-token-name="{initial_name}"
          data-access-token-description="{description}" data-access-token-create="{INDEX}"
          data-access-token-scopes="{selected}" data-access-token-table-url="{INDEX}" data-access-token-new="{NEW}"
          data-access-token-granular-new="{GRANULAR_NEW}" data-access-token-legacy-new="{NEW}"
          data-access-token-granular-tokens-enforced="false" data-access-token-agentic-available="false"
          data-access-token-can-enable-sudo="false" data-access-token-max-date="{max_date}T00:00:00Z"
          data-access-token-min-date="{min_date}T00:00:00Z"
          data-access-token-pat-expiration-required="true" data-access-token-max-expiration-days="365"
          data-access-token-revoke="/api/v4/personal_access_tokens"
          data-access-token-rotate="/api/v4/personal_access_tokens"
          data-access-token-show="/api/v4/personal_access_tokens?user_id=:id"></div>{feeds}</div>"#,
        max_date = today + Days::new(365),
        min_date = today + Days::new(1),
    );
    stock_settings::render(
        app,
        headers,
        owner,
        screen,
        stock_settings::Body {
            assets: STOCK_DEPS,
            ..stock_settings::Body::html(&content)
        },
    )
    .await
}

fn scope_options() -> Value {
    Value::Array(
        PERSONAL_TOKEN_SCOPES
            .iter()
            .map(|value| {
                let text = match *value {
                    "api" => "Grants complete read/write access to the API.",
                    "read_api" => "Grants read access to the API.",
                    "read_repository" => {
                        "Grants read-only access to repositories using Git-over-HTTP."
                    }
                    "write_repository" => {
                        "Grants read-write access to repositories using Git-over-HTTP."
                    }
                    "read_registry" => "Grants read-only access to the container registry.",
                    "write_registry" => "Grants write access to the container registry.",
                    "self_rotate" => "Grants permission for token to rotate itself.",
                    _ => "",
                };
                json!({"value":value,"text":text})
            })
            .collect(),
    )
}
