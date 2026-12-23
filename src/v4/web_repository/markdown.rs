use crate::{
    access::{WebResult, missing},
    lfs::pointers::pointer,
    repository::Repo,
    v4::{files::lookup_blob, wiki::attachments},
};
use axum::{
    Json,
    http::header,
    response::{IntoResponse, Response},
};
use percent_encoding::percent_decode_str;
use pulldown_cmark::{Event, Parser, Tag, TagEnd, html::push_html};
use serde_json::json;
use url::{ParseError, Url};

const MARKDOWN_LIMIT: u64 = 512 * 1024;

/// `wiki` is the wiki's path when the text belongs to a wiki page.
pub(in crate::v4) fn preview(text: &str, wiki: Option<&str>) -> WebResult<Json<serde_json::Value>> {
    crate::v4::issues::validate_text(text, 65536, false)?;
    Ok(Json(json!({
        "body": render_from(text, wiki.map(Uploads::Wiki), None),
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

/// Where the attachments of a document are served.
#[derive(Clone, Copy)]
enum Uploads<'a> {
    Project(i64),
    Wiki(&'a str),
}

impl Uploads<'_> {
    /// The editor stores relative upload URLs. Serve links via the project's ACL.
    fn resolve(self, destination: &str) -> Option<String> {
        match self {
            Self::Project(id) => {
                let (secret, name) = destination.strip_prefix("/uploads/")?.split_once('/')?;
                (secret.len() == 32
                    && secret.bytes().all(|c| c.is_ascii_hexdigit())
                    && !name.is_empty()
                    && !name.contains('/'))
                .then(|| format!("/-/project/{id}{destination}"))
            }
            Self::Wiki(base) => {
                let path = destination.split(['?', '#']).next()?;
                let path = percent_decode_str(path).decode_utf8().ok()?;
                attachments::is_path(&path).then(|| format!("{base}/{destination}"))
            }
        }
    }
}

pub(in crate::v4) fn render(source: &str) -> String {
    render_with_uploads(source, None)
}

pub(in crate::v4) fn render_with_uploads(source: &str, project: Option<i64>) -> String {
    render_tracked(source, project, None)
}

/// Renders a page of the wiki at `base`.
pub(in crate::v4) fn render_wiki(source: &str, base: &str) -> String {
    render_from(source, Some(Uploads::Wiki(base)), None)
}

pub(in crate::v4) fn render_tracked(
    source: &str,
    project: Option<i64>,
    tracker: Option<&crate::v4::integrations::tracker::Tracker>,
) -> String {
    render_from(source, project.map(Uploads::Project), tracker)
}

fn render_from(
    source: &str,
    uploads: Option<Uploads<'_>>,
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
            if safe && let Some(url) = uploads.and_then(|uploads| uploads.resolve(dest_url)) {
                *dest_url = url.into();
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

    #[test]
    fn wiki_attachments_start_from_the_wiki_and_other_links_stay_relative() {
        let hash = "a".repeat(32);
        for (destination, expected) in [
            (format!("uploads/{hash}/a.txt"), "/p/-/wikis/"),
            (format!("uploads/{hash}/a.txt?x=1#top"), "/p/-/wikis/"),
            (format!("uploads/{hash}/%D0%B4.txt"), "/p/-/wikis/"),
            (format!("uploads/{hash}/..%2Fadmin"), ""),
            (format!("uploads/{hash}/.hidden"), ""),
            (format!("uploads/{hash}/deep/a.txt"), ""),
            (String::from("uploads/notes"), ""),
            (format!("/uploads/{hash}/a.txt"), ""),
            (String::from("home"), ""),
        ] {
            assert_eq!(
                render_wiki(&format!("[x]({destination})"), "/p/-/wikis"),
                format!("<p><a href=\"{expected}{destination}\">x</a></p>\n")
            );
        }
    }
}
