use super::{GRANULAR_NEW, INDEX, NEW, feeds};
use crate::{
    App,
    access::{PERSONAL_TOKEN_SCOPES, WebResult, internal, missing},
    web::{auxiliary_page, escape, stock_settings},
};
use axum::{
    http::{HeaderMap, HeaderValue, Uri, header},
    response::{IntoResponse, Redirect, Response},
};
use chrono::{Days, Utc};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const ASSETS: &str = include_str!("../../../../web/settings/stock_pat_assets.html");
const STOCK_DEPS: &str = include_str!("../../../../web/settings/stock_pat_entry_assets.html");

const STOCK_STYLE_HASHES: &str = concat!(
    "'sha256-iQi8HnDMYhR/rg/stOXBtxyJeqmkqxpSKKGnAlAKC1w=' ",
    "'sha256-uwAo7+nYBlbhLMiKLQ7qeDacBcbZyIDxAuoqFe2BgAQ=' ",
    "'sha256-zisRE3ufxWo5wCyGP6QFuJ7bRaalgv8sGEe8iTW9yRU=' ",
    "'sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=' ",
);

pub(super) async fn page(
    app: &App,
    headers: &HeaderMap,
    uri: Uri,
    owner: &str,
) -> WebResult<Response> {
    let (title, mount, page, chunk, screen) = match uri.path() {
        GRANULAR_NEW => (
            "Generate fine-grained token",
            "js-create-granular-token-app",
            "granular_new",
            "pages.user_settings.personal_access_tokens.granular_new.e7ff7702.chunk.js",
            stock_settings::PAT_GRANULAR,
        ),
        NEW => (
            "Generate legacy token",
            "js-create-legacy-token-app",
            "legacy_new",
            "pages.user_settings.personal_access_tokens.legacy_new.f6ba306b.chunk.js",
            stock_settings::PAT_LEGACY,
        ),
        _ => (
            "Personal access tokens",
            "js-personal-access-token-app",
            "index",
            "pages.user_settings.personal_access_tokens.3ecd1c0f.chunk.js",
            stock_settings::PAT,
        ),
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
    if stock_settings::enabled(app, screen) {
        return stock_settings::render(
            app,
            headers,
            owner,
            screen,
            stock_settings::Body {
                assets: STOCK_DEPS,
                ..stock_settings::Body::html(&content)
            },
        )
        .await;
    }
    let (id, name): (i64, String) = sqlx::query_as(
        "SELECT api_id,coalesce(display_name,username) FROM accounts WHERE username=$1",
    )
    .bind(owner)
    .fetch_optional(&app.db)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    let bootstrap = json!({
        "revision":"1d622aeef06", "version":"19.6.2",
        "api_version":"v4", "relative_url_root":"", "asset_host":null,
        "webpack_public_path":"/assets/webpack/",
        "gitlab_url":app.origin.origin().ascii_serialization(),
        "secure":app.origin.scheme()=="https",
        "features":{}, "user_color_mode":"light", "user_color_scheme":"white",
        "current_user_id":id,"current_username":owner,"current_user_fullname":name,
        "current_user_avatar_url":format!("/api/v4/users/{id}/avatar"),
        "sprite_icons":"/assets/icons-c33971e20f30a791de3ca935bad7098d65eac64b537ff98fed28c2589f917fd9.svg",
        "pat_prefix":"glpat-", "first_day_of_week":1, "time_display_relative":true
    }).to_string().replace('<',"\\u003c");
    let nonce = uuid::Uuid::new_v4().simple();
    let bundle = format!(
        r#"<meta name="csrf-token" content="{nonce}"><script nonce="{nonce}">window.gon={bootstrap};window.gl={{onlySendDuoEvents:true,duoEvents:[]}};</script>
        {ASSETS}{STOCK_DEPS}<script defer src="/assets/webpack/{chunk}"></script>"#
    );
    let content = format!(
        r#"<script nonce="{nonce}">document.body.dataset.page='user_settings:personal_access_tokens:{page}';</script>{content}"#,
    );
    let mut response = auxiliary_page(headers, title, &content, false, &bundle);
    let policy = format!(
        "default-src 'none'; script-src 'self' 'nonce-{nonce}'; style-src 'self' {STOCK_STYLE_HASHES}; style-src-attr 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; font-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    );
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_str(&policy).map_err(internal)?,
    );
    Ok(response)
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
