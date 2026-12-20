//! GitLab FOSS app/views/{layouts/errors,errors/not_found,errors/_footer}.html.haml.
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, header},
    response::Response,
};

pub(super) fn render_not_found(headers: &HeaderMap, path: &str, response: &mut Response) {
    // Keep API, Git transport, AJAX, and asset errors in their original representation.
    if !super::accepts_html(headers)
        || headers.contains_key("x-requested-with")
        || matches!(
            path.split('/').nth(1),
            Some("api" | "assets" | "oauth" | "health")
        )
        || path.contains(".git/")
        || path.ends_with(".json")
        || path.ends_with("/info/refs")
    {
        return;
    }
    let session = if crate::sessions::has_browser_authorization(headers) {
        r##"<a class="js-sign-out-link" href="#">Sign out and sign in with a different account</a>
<form action="/users/sign_out" class="js-sign-out-form" method="post"></form>"##
    } else {
        r#"<a href="/users/sign_in?redirect_to_referer=yes">Sign In / Register</a>"#
    };
    let nonce = uuid::Uuid::new_v4().simple();
    let policy = format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'self'; img-src 'self'; font-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    );
    let html = format!(
        include_str!("../../web/errors/not_found.html"),
        nonce = nonce,
        lang = crate::sessions::page_locale(headers),
        session = session,
        brand = super::brand::current().name_html()
    );
    let output = response.headers_mut();
    output.remove(header::CONTENT_LENGTH);
    output.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    output.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_str(&policy).expect("static policy with UUID"),
    );
    output.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    output.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    *response.body_mut() = Body::from(html);
}
