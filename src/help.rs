use crate::{App, access::identify, web::auxiliary_page};
use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};

const ASSETS: &str = r#"<link rel="stylesheet" href="/assets/help.css"><script defer src="/assets/help.js"></script>"#;

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/help", get(index))
        .route("/help/", get(index))
        .route(
            "/help/docs",
            get(|| async { found("https://docs.gitlab.com") }),
        )
        .route("/help/shortcuts", get(|| async { StatusCode::NOT_FOUND }))
        .route("/help/instance_configuration", get(configuration))
        .route("/help/{*path}", get(documentation))
        .route(
            "/assets/help.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/help/style.css"),
                )
            }),
        )
        .route(
            "/assets/help.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/help/actions.js"),
                )
            }),
        )
}

fn found(destination: &str) -> Response {
    (StatusCode::FOUND, [(header::LOCATION, destination)]).into_response()
}

// The shipped CE release redirects ordinary help pages to its versioned public documentation.
fn documentation_url(path: &str) -> Option<url::Url> {
    let path = path.trim_end_matches('/');
    if path.is_empty() || path.starts_with("drawers/") {
        return None;
    }
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let name = match name.rsplit_once('.') {
        Some((stem, "md" | "markdown" | "html")) => stem,
        Some(_) => return None,
        None => name,
    };
    let name = name
        .strip_suffix("_index")
        .or_else(|| name.strip_suffix("index"))
        .unwrap_or(name);
    let mut destination =
        url::Url::parse("https://docs.gitlab.com/19.6/").expect("fixed documentation host");
    {
        let mut parts = destination.path_segments_mut().expect("absolute URL");
        parts.pop_if_empty();
        for component in dir
            .split('/')
            .filter(|p| !p.is_empty())
            .chain((!name.is_empty()).then_some(name))
        {
            if component == "."
                || component == ".."
                || component.contains('\\')
                || component.chars().any(char::is_control)
            {
                return None;
            }
            parts.push(component);
        }
        if dir.is_empty() && name.is_empty() {
            parts.push("");
        }
        parts.push("");
    }
    Some(destination)
}

async fn documentation(Path(path): Path<String>) -> Response {
    match documentation_url(&path) {
        Some(url) => found(url.as_str()),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn index(State(app): State<App>, headers: HeaderMap) -> Response {
    let guest = identify(&app.db, &headers).await.is_err();
    let body = include_str!("../web/help/landing.html")
        .replace("<!-- article -->", include_str!("../web/help/index.html"));
    auxiliary_page(
        &headers,
        "Help",
        &format!(r#"<div class="help-body">{body}</div>"#),
        guest,
        ASSETS,
    )
}

async fn configuration(State(app): State<App>, headers: HeaderMap) -> Response {
    let guest = identify(&app.db, &headers).await.is_err();
    let fingerprint = app.ssh_info.as_ref().map_or_else(
        || "SSH is disabled.".to_owned(),
        |info| format!("ED25519 <code>{}</code>", info.fingerprint),
    );
    let content = include_str!("../web/help/configuration.html")
        .replace("{{fingerprint}}", &fingerprint)
        .replace(
            "{{git-request-bytes}}",
            &app.max_git_request_bytes.to_string(),
        )
        .replace(
            "{{generic-bytes}}",
            &crate::v4::GENERIC_PACKAGE_MAX_BYTES.to_string(),
        );
    auxiliary_page(
        &headers,
        "Instance Configuration · Help",
        &format!(r#"<div class="help-body">{content}</div>"#),
        guest,
        ASSETS,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versioned_locations_match_the_release() {
        for (path, expected) in [
            ("user/_index.md", "user/"),
            ("user/profile", "user/profile/"),
            ("_index.md", "/"),
            ("a b/help.markdown", "a%20b/help/"),
        ] {
            assert_eq!(
                documentation_url(path).unwrap().as_str(),
                format!("https://docs.gitlab.com/19.6/{expected}")
            );
        }
        for path in ["user.json", "../other", "drawers/user/profile", "a\\b"] {
            assert!(documentation_url(path).is_none());
        }
    }
}
