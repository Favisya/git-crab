use crate::{
    access::{WebResult, missing},
    lfs::pointers::pointer,
    repository::Repo,
    v4::files::lookup_blob,
};
use axum::{
    Json,
    http::header,
    response::{IntoResponse, Response},
};
use pulldown_cmark::{Event, Parser, Tag, TagEnd, html::push_html};
use serde_json::json;
use url::{ParseError, Url};

const MARKDOWN_LIMIT: u64 = 512 * 1024;

pub(in crate::v4) fn preview(text: &str) -> WebResult<Json<serde_json::Value>> {
    crate::v4::issues::validate_text(text, 65536, false)?;
    Ok(Json(json!({
        "body": render_with_uploads(text, None),
        "references": {"users": [], "suggestions": [], "commands": ""}
    })))
}

pub(in crate::v4) fn supports_path(path: &str) -> bool {
    let extension = std::path::Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase);
    matches!(
        extension.as_deref(),
        Some("md" | "markdown" | "mdown" | "mkd" | "mkdn" | "rmd")
    )
}

pub(in crate::v4) fn supports_size(size: u64) -> bool {
    (1..=MARKDOWN_LIMIT).contains(&size)
}

pub(in crate::v4) fn source(bytes: &[u8]) -> Option<&str> {
    if !supports_size(bytes.len() as u64) || bytes.contains(&0) || pointer(bytes).is_some() {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}

pub(super) async fn load(repo: &Repo, commit: &str, path: &str) -> WebResult<Option<String>> {
    if !supports_path(path) {
        return Ok(None);
    }
    read_text(repo, commit, path, MARKDOWN_LIMIT).await
}

pub(super) async fn read_text(
    repo: &Repo,
    commit: &str,
    path: &str,
    limit: u64,
) -> WebResult<Option<String>> {
    let blob = lookup_blob(repo, commit, path).await?;
    let bytes = repo.read(&["cat-file", "blob", &blob.id], limit).await?;
    if bytes.is_empty() || bytes.contains(&0) || pointer(&bytes).is_some() {
        return Ok(None);
    }
    Ok(String::from_utf8(bytes).ok())
}

pub(super) async fn page(repo: &Repo, commit: &str, path: &str) -> WebResult<Response> {
    let text = load(repo, commit, path).await?.ok_or_else(missing)?;
    // CE projects/blob/viewers/_markup supplies this wrapper for the blob
    // and repository README. Work-item descriptions own their own .md root.
    let html = format!(
        r#"<div class="file-content js-markup-content md">{}</div>"#,
        render(&text)
    );
    Ok((
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Json(json!({"html": html})),
    )
        .into_response())
}

fn safe_destination(value: &str) -> bool {
    if value.trim() != value
        || value.starts_with("//")
        || value.contains('\\')
        || value.chars().any(char::is_control)
    {
        return false;
    }
    match Url::parse(value) {
        Ok(url) => matches!(url.scheme(), "http" | "https"),
        Err(ParseError::RelativeUrlWithoutBase) => true,
        Err(_) => false,
    }
}

pub(in crate::v4) fn render(source: &str) -> String {
    render_with_uploads(source, None)
}

pub(in crate::v4) fn render_with_uploads(source: &str, project: Option<i64>) -> String {
    render_tracked(source, project, None)
}

pub(in crate::v4) fn render_tracked(
    source: &str,
    project: Option<i64>,
    tracker: Option<&crate::v4::integrations::tracker::Tracker>,
) -> String {
    let mut destinations = Vec::new();
    let mut code = false;
    let mut remaining = 1000;
    let events = Parser::new(source).filter_map(|mut event| match event {
        Event::Html(data) | Event::InlineHtml(data) => Some(Event::Text(data)),
        Event::Start(Tag::CodeBlock(_)) => {
            code = true;
            Some(event)
        }
        Event::End(TagEnd::CodeBlock) => {
            code = false;
            Some(event)
        }
        Event::Text(ref text) if !code && destinations.is_empty() => {
            if let Some(html) = tracker.and_then(|t| t.linkify(text, &mut remaining)) {
                Some(Event::InlineHtml(html.into()))
            } else {
                Some(event)
            }
        }
        Event::Start(
            Tag::Link {
                ref mut dest_url, ..
            }
            | Tag::Image {
                ref mut dest_url, ..
            },
        ) => {
            let safe = safe_destination(dest_url);
            // The editor stores relative upload URLs. Serve links via the project's ACL.
            if safe
                && let Some(id) = project
                && let Some((secret, name)) = dest_url
                    .strip_prefix("/uploads/")
                    .and_then(|path| path.split_once('/'))
                && secret.len() == 32
                && secret.bytes().all(|c| c.is_ascii_hexdigit())
                && !name.is_empty()
                && !name.contains('/')
            {
                *dest_url = format!("/-/project/{id}{dest_url}").into();
            }
            destinations.push(safe);
            safe.then_some(event)
        }
        Event::End(TagEnd::Link | TagEnd::Image) => {
            destinations.pop().unwrap_or(false).then_some(event)
        }
        _ => Some(event),
    });
    let mut output = String::new();
    push_html(&mut output, events);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_eligibility_excludes_unhandled_blob_content() {
        assert!(supports_path("docs/README.MD"));
        assert!(!supports_path("docs/README.txt"));
        assert_eq!(source(b"# README"), Some("# README"));
        assert_eq!(source(b""), None);
        assert_eq!(source(b"abc\0"), None);
        assert_eq!(source(&[0xff]), None);
        assert!(!supports_size(MARKDOWN_LIMIT + 1));
        let lfs = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 100\n",
            "a".repeat(64)
        );
        assert_eq!(source(lfs.as_bytes()), None);
    }

    #[test]
    fn renders_markdown_and_removes_unsafe_markup_and_destinations() {
        let output = render(
            "# Example\n\n```rust\nlet sum = 2 + 2;\n```\n\n\
             [guide](./guide.md) [site](https://example.test/) [bad](JaVaScRiPt&colon;alert%281%29)\n\n\
             ![bad image](data:image/svg+xml,bad) ![remote](//example.test/a.png)\n\n\
             <script>example()</script>\n\nA <img src=x onerror=example()> B",
        );
        assert!(output.contains("<h1>Example</h1>"));
        assert!(output.contains("<pre><code class=\"language-rust\">let sum = 2 + 2;"));
        assert!(output.contains("href=\"./guide.md\""));
        assert!(output.contains("href=\"https://example.test/\""));
        assert!(output.contains("&lt;script&gt;"));
        assert!(output.contains("&lt;img"));
        assert_eq!(output.matches("href=").count(), 2);
        assert!(!output.contains("<img"));
    }
}
