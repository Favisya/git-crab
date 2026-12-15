use crate::{
    App,
    access::{WebError, WebResult, profile_actor},
};
use async_graphql::SimpleObject;
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use serde::Serialize;

#[derive(SimpleObject, Serialize)]
pub(super) struct Metadata {
    version: &'static str,
    revision: &'static str,
    enterprise: bool,
    plan: Option<&'static str>,
    kas: Kas,
}

#[derive(Default, SimpleObject, Serialize)]
#[serde(rename_all = "camelCase")]
struct Kas {
    enabled: bool,
    external_url: Option<String>,
    #[graphql(name = "externalK8sProxyUrl")]
    external_k8s_proxy_url: Option<String>,
    version: Option<String>,
}

pub(super) fn metadata() -> Metadata {
    // Keep the advertised API revision consistent with the bundled CE client.
    Metadata {
        version: "19.6.2",
        revision: "1d622aeef06",
        enterprise: false,
        plan: Some("free"),
        kas: Kas::default(),
    }
}

pub(super) async fn get(State(app): State<App>, headers: HeaderMap) -> WebResult<Json<Metadata>> {
    profile_actor(&app.db, &headers).await.map_err(|error| {
        if error.0 == StatusCode::UNAUTHORIZED {
            WebError(StatusCode::UNAUTHORIZED, "401 Unauthorized")
        } else {
            error
        }
    })?;
    Ok(Json(metadata()))
}
