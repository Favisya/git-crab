pub(super) mod feeds;
mod stock_pat;

use crate::{
    App,
    access::{WebError, WebResult},
    sessions::{authenticate_browser, redirect_to_login},
    web::accepts_html,
};
use axum::{
    extract::{OriginalUri, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};

pub(super) const INDEX: &str = "/-/user_settings/personal_access_tokens";
pub(super) const NEW: &str = "/-/user_settings/personal_access_tokens/legacy/new";
pub(super) const GRANULAR_NEW: &str = "/-/user_settings/personal_access_tokens/granular/new";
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
    stock_pat::page(&app, &headers, uri, &owner).await
}
