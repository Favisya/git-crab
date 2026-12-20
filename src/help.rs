use crate::{
    App,
    access::identify,
    web::{Content, escape},
};
use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};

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

fn page(headers: &HeaderMap, title: &str, body: String, guest: bool) -> Response {
    axum::Extension(Content {
        title: title.into(),
        body,
        guest,
        assets: String::new(),
        lang: crate::sessions::page_locale(headers),
    })
    .into_response()
}

async fn index(State(app): State<App>, headers: HeaderMap) -> Response {
    let guest = identify(&app.db, &headers).await.is_err();
    let version = if guest {
        ""
    } else {
        concat!(
            r#" <a href="https://github.com/git-rust/git-crab">v"#,
            env!("CARGO_PKG_VERSION"),
            "</a>"
        )
    };
    let body = format!(
        include_str!("../web/help/landing.html"),
        brand = crate::web::brand::current().name_html(),
        version = version,
        article = include_str!("../web/help/index.html")
    );
    page(&headers, "Help", body, guest)
}

async fn configuration(State(app): State<App>, headers: HeaderMap) -> Response {
    let guest = identify(&app.db, &headers).await.is_err();
    let ssh = app.ssh_info.as_ref().map_or_else(
        || "<p>SSH is disabled.</p>".to_owned(),
        |info| {
            format!(
                r#"<p>Below are the fingerprints for the current instance SSH host keys.</p>
<div class="table-responsive"><table>
<thead><tr><th>Algorithm</th><th>SHA256</th></tr></thead>
<tbody><tr><td>ED25519</td><td><code>{}</code></td></tr></tbody>
</table></div>"#,
                escape(&info.fingerprint)
            )
        },
    );
    let body = format!(
        include_str!("../web/help/configuration.html"),
        ssh = ssh,
        git_bytes = app.max_git_request_bytes,
        package_bytes = crate::v4::GENERIC_PACKAGE_MAX_BYTES,
    );
    page(&headers, "Instance Configuration", body, guest)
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
