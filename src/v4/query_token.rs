// GitLab QA and older v4 clients place a personal token in the query string.
use axum::{
    extract::Request,
    http::{HeaderValue, StatusCode, Uri, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

pub(super) async fn extract(mut request: Request, next: Next) -> Response {
    let query = request.uri().query().unwrap_or_default();
    let mut token = None;
    let mut kept = Vec::new();
    for item in query.split('&') {
        let mut parsed = url::form_urlencoded::parse(item.as_bytes());
        if let Some((key, value)) = parsed.next()
            && key == "private_token"
        {
            if token.is_some() || value.is_empty() || value.len() > 512 {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            token = Some(value.into_owned());
        } else if !item.is_empty() {
            kept.push(item);
        }
    }
    if let Some(token) = token {
        let filtered = if kept.is_empty() {
            request.uri().path().to_owned()
        } else {
            format!("{}?{}", request.uri().path(), kept.join("&"))
        };
        let Ok(uri) = filtered.parse::<Uri>() else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        *request.uri_mut() = uri;
        if !request.headers().contains_key("private-token")
            && !request.headers().contains_key(header::AUTHORIZATION)
        {
            let Ok(mut header) = HeaderValue::from_str(&token) else {
                return StatusCode::UNAUTHORIZED.into_response();
            };
            header.set_sensitive(true);
            request.headers_mut().insert("private-token", header);
        }
    }
    let read = matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    );
    let handler = next.run(request);
    let mut response = if read {
        crate::access::READ_API_REQUEST.scope((), handler).await
    } else {
        handler.await
    };
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}
