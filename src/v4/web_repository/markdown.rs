use crate::web::escape;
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
use regex::Regex;
use serde_json::json;
use std::{collections::HashMap, sync::LazyLock};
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

/// Stands in for the text of a heading that has no letters or digits.
const EMPTY_SLUG: &str = "heading";

/// Gives headings the ids and permalinks that CE's scripts and styles look for.
#[derive(Default)]
struct Headings {
    /// Slugs in use, with the last number appended to each.
    used: HashMap<String, usize>,
    /// Output position and text of the heading being read.
    open: Option<(usize, String)>,
}

impl Headings {
    /// Call before `event` is added to `output`.
    fn observe(&mut self, event: &Event<'_>, output: &mut Vec<Event<'_>>) {
        match event {
            Event::Start(Tag::Heading { .. }) => self.open = Some((output.len(), String::new())),
            Event::End(TagEnd::Heading(_)) => {
                let Some((start, text)) = self.open.take() else {
                    return;
                };
                let slug = self.slug(&text);
                if let Event::Start(Tag::Heading { id, .. }) = &mut output[start] {
                    *id = Some(format!("user-content-{slug}").into());
                }
                let label = escape(&text);
                // A slug has no characters that need escaping in an attribute.
                let permalink = format!(
                    r##"<a class="anchor" href="#{slug}" aria-label="Link to heading '{label}'"></a>"##
                );
                // CE's table of contents takes the first link of a heading.
                output.insert(start + 1, Event::InlineHtml(permalink.into()));
            }
            Event::Text(part) | Event::Code(part) => {
                if let Some((_, text)) = &mut self.open {
                    text.push_str(part);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some((_, text)) = &mut self.open {
                    text.push(' ');
                }
            }
            _ => {}
        }
    }

    /// GLFM keeps letters, marks, numbers, connectors, hyphens and spaces, and numbers repeats from 1.
    fn slug(&mut self, text: &str) -> String {
        static REJECTED: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"[^\p{L}\p{M}\p{N}\p{Pc} -]").unwrap());
        let mut base = REJECTED
            .replace_all(&text.to_lowercase(), "")
            .replace(' ', "-");
        // An emoji can leave an invisible variation selector behind.
        if !base.contains(char::is_alphanumeric) {
            base = EMPTY_SLUG.to_owned();
        }
        let mut slug = base.clone();
        while self.used.contains_key(&slug) {
            let count = self.used.entry(base.clone()).or_default();
            *count += 1;
            slug = format!("{base}-{count}");
        }
        self.used.insert(slug.clone(), 0);
        slug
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
    let mut rewrite = |mut event| match event {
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
    };
    let mut headings = Headings::default();
    let mut events = Vec::new();
    for event in Parser::new(source) {
        headings.observe(&event, &mut events);
        events.extend(rewrite(event));
    }
    let mut output = String::new();
    push_html(&mut output, events.into_iter());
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
        assert!(
            output.contains(r##"<h1 id="user-content-example"><a class="anchor" href="#example""##)
        );
        assert!(output.contains("<pre><code class=\"language-rust\">let sum = 2 + 2;"));
        assert!(output.contains("href=\"./guide.md\""));
        assert!(output.contains("href=\"https://example.test/\""));
        assert!(output.contains("&lt;script&gt;"));
        assert!(output.contains("&lt;img"));
        assert_eq!(output.matches("href=").count(), 3);
        assert!(!output.contains("<img"));
    }

    #[test]
    fn heading_slugs_follow_glfm_and_number_repeats() {
        let mut headings = Headings::default();
        for (text, slug) in [
            (
                "This heading has spaces in it",
                "this-heading-has-spaces-in-it",
            ),
            (
                "This heading has a :thumbsup: in it",
                "this-heading-has-a-thumbsup-in-it",
            ),
            ("한글: Быстрый СТАРТ", "한글-быстрый-старт"),
            (
                "This heading has spaces in it",
                "this-heading-has-spaces-in-it-1",
            ),
            (
                "This heading has spaces in it",
                "this-heading-has-spaces-in-it-2",
            ),
            (
                "Has 3.5 in it (and parentheses)",
                "has-35-in-it-and-parentheses",
            ),
            (
                "Has  multiple spaces and --- hyphens_and_underscores",
                "has--multiple-spaces-and-----hyphens_and_underscores",
            ),
            ("Foo 1", "foo-1"),
            ("Foo", "foo"),
            ("Foo", "foo-2"),
            ("Foo 1", "foo-1-1"),
            ("2026", "2026"),
            ("!?", "heading"),
            ("🚀", "heading-1"),
            ("🚀", "heading-2"),
            ("\u{2764}\u{fe0f}", "heading-3"),
            ("Heading", "heading-4"),
            ("Heading 1", "heading-1-1"),
        ] {
            assert_eq!(headings.slug(text), slug, "{text}");
        }
    }

    #[test]
    fn headings_carry_an_id_and_a_permalink_that_text_cannot_break_out_of() {
        assert_eq!(
            render("Set *up* `x`\nnow\n==="),
            "<h1 id=\"user-content-set-up-x-now\"><a class=\"anchor\" href=\"#set-up-x-now\" \
             aria-label=\"Link to heading 'Set up x now'\"></a>Set <em>up</em> <code>x</code>\nnow</h1>\n"
        );
        assert_eq!(
            render("### [Linked](home)\n\n## 🚀"),
            "<h3 id=\"user-content-linked\"><a class=\"anchor\" href=\"#linked\" \
             aria-label=\"Link to heading 'Linked'\"></a><a href=\"home\">Linked</a></h3>\n\
             <h2 id=\"user-content-heading\"><a class=\"anchor\" href=\"#heading\" \
             aria-label=\"Link to heading '🚀'\"></a>🚀</h2>\n"
        );
        let output = render("## \"'><b onclick=x>location</b> &quot; onfocus=y {#body .z}");
        assert!(
            output.starts_with(r##"<h2 id="user-content-location--onfocusy-body-z">"##),
            "{output}"
        );
        assert!(
            output.contains(r##"href="#location--onfocusy-body-z""##),
            "{output}"
        );
        assert!(
            output.contains(
                r#"aria-label="Link to heading '&quot;&#39;&gt;location &quot; onfocus=y {#body .z}'""#
            ),
            "{output}"
        );
        assert!(!output.contains("<b"), "{output}");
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
