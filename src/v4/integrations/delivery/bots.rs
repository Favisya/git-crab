use crate::{
    App,
    v4::{input::WriteResult, web_repository::markdown},
};
use anyhow::{Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;
use url::{Url, form_urlencoded};
use uuid::Uuid;

fn text<'a>(props: &'a Value, field: &str) -> Option<&'a str> {
    props[field].as_str().filter(|v| !v.trim().is_empty())
}

fn hostname<'a>(slug: &str, props: &'a Value) -> &'a str {
    text(props, "hostname").unwrap_or(if slug == "matrix" {
        "https://matrix-client.matrix.org"
    } else {
        "https://api.telegram.org"
    })
}

pub(super) fn endpoint(slug: &str, props: &Value, id: Uuid) -> Result<Url> {
    if slug == "pushover" {
        return Ok(Url::parse("https://api.pushover.net/1/messages.json")?);
    }
    let raw = hostname(slug, props);
    let mut url = Url::parse(raw)?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.query().is_none()
            && !raw.chars().any(char::is_control),
        "invalid integration URL"
    );
    let token = text(props, "token").unwrap_or_default();
    ensure!(!token.chars().any(char::is_control), "invalid token");
    let mut segments = url
        .path_segments_mut()
        .map_err(|_| anyhow::anyhow!("invalid endpoint"))?;
    segments.pop_if_empty();
    if slug == "matrix" {
        let room = text(props, "room").unwrap_or_default();
        ensure!(!matches!(room, "." | ".."), "invalid room");
        // Matrix treats the final path component as a client transaction ID.
        // Unlike a new timestamp per attempt, the numeric ID survives retries.
        segments.extend([
            "_matrix",
            "client",
            "v3",
            "rooms",
            room,
            "send",
            "m.room.message",
            &id.as_u128().to_string(),
        ]);
    } else {
        segments.push(&format!("bot{token}")).push("sendMessage");
    }
    drop(segments);
    ensure!(url.as_str().len() <= 2048, "integration URL too long");
    Ok(url)
}

pub(in crate::v4::integrations) async fn validate_chat(
    app: &App,
    slug: &str,
    props: &Value,
) -> WriteResult<()> {
    let mut errors = Vec::new();
    let required: &[&str] = if slug == "pushover" {
        &["api_key", "user_key", "priority"]
    } else {
        if text(props, "token").is_none() || (slug == "matrix" && text(props, "room").is_none()) {
            errors.push(":webhook=>[\"can't be blank\", \"must be a valid URL\"]".to_owned());
        } else if endpoint(slug, props, Uuid::nil()).is_err() {
            errors.push(":webhook=>[\"is invalid or disallowed\"]".to_owned());
        } else if let Some(host) = text(props, "hostname")
            && app.webhook_remote.webhook_url(host).await.is_err()
        {
            let parsed = Url::parse(host).ok();
            let reason = match parsed.as_ref().and_then(Url::host) {
                Some(url::Host::Ipv4(ip)) if ip.is_loopback() => {
                    "is blocked: Requests to localhost are not allowed"
                }
                Some(url::Host::Ipv6(ip)) if ip.is_loopback() => {
                    "is blocked: Requests to localhost are not allowed"
                }
                Some(url::Host::Domain("localhost")) => {
                    "is blocked: Requests to localhost are not allowed"
                }
                _ => "is invalid or disallowed",
            };
            errors.push(format!(":webhook=>[\"{reason}\"]"));
        }
        &["token", "room"]
    };
    for field in required {
        if text(props, field).is_none() {
            errors.push(format!(":{field}=>[\"can't be blank\"]"));
        }
    }
    if slug == "telegram"
        && let Some(thread) = text(props, "thread")
        && thread.trim().parse::<i64>().is_err()
    {
        let reason = if thread.parse::<f64>().is_ok() {
            "must be an integer"
        } else {
            "is not a number"
        };
        errors.push(format!(":thread=>[\"{reason}\"]"));
    }
    if !errors.is_empty() {
        let message = format!("Failed to update integration. {{{}}}", errors.join(", "));
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            axum::Json(json!({"message":message})),
        )
            .into());
    }
    Ok(())
}

pub(super) fn matrix(summary: &str) -> Value {
    static LINKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(<a href="[^"]*")>"#).unwrap());
    let html = markdown::render(summary).replace("<p>", "<p dir=\"auto\">");
    let formatted = LINKS.replace_all(
        html.trim(),
        r#"$1 rel="nofollow noreferrer noopener" target="_blank">"#,
    );
    json!({"body":summary,"msgtype":"m.notice","format":"org.matrix.custom.html","formatted_body":formatted})
}

pub(super) fn telegram(summary: &str, props: &Value) -> Value {
    let mut body = json!({"text":summary,"chat_id":props["room"],"parse_mode":"HTML"});
    if let Some(thread) = text(props, "thread") {
        body["message_thread_id"] = json!(thread);
    }
    body
}

pub(super) fn plaintext(body: &mut Value) {
    // Decode only markup emitted by Format. User-provided tags are still
    // escaped at this point, so they cannot become links or formatting.
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"<a href="([^"]*)">([^<]*)</a>"#).unwrap());
    let Some(fields) = body.as_object_mut() else {
        return;
    };
    fields.remove("parse_mode");
    let source = fields["text"]
        .as_str()
        .unwrap_or_default()
        .replace("<b>", "")
        .replace("</b>", "");
    let plain = LINK
        .replace_all(&source, "$2 ($1)")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    fields.insert("text".into(), json!(plain));
}

pub(super) fn pushover(data: &Value, props: &Value, project: &str) -> Value {
    let action = if data["before"]
        .as_str()
        .is_some_and(|s| s.chars().all(|c| c == '0'))
    {
        "pushed new"
    } else if data["after"]
        .as_str()
        .is_some_and(|s| s.chars().all(|c| c == '0'))
    {
        "deleted"
    } else {
        "push to"
    };
    let mut message = format!(
        "{} {action} branch \"{}\".",
        data["user"].as_str().unwrap_or_default(),
        data["ref"].as_str().unwrap_or_default()
    );
    if let Some(total) = data["total_commits_count"].as_u64().filter(|n| *n > 0) {
        message.push_str(&format!("\nTotal commits count: {total}"));
    }
    let name = format!(
        "{} / {}",
        data["namespace"].as_str().unwrap_or_default(),
        data["name"].as_str().unwrap_or_default()
    );
    let mut body = json!({"token":props["api_key"],"user":props["user_key"],"device":props["device"],
        "priority":props["priority"],"title":name,"message":message,"url":project,"url_title":format!("See project {name}")});
    if let Some(sound) = text(props, "sound") {
        body["sound"] = json!(sound);
    }
    body
}

pub(super) fn encode_form(body: &Value) -> Vec<u8> {
    let mut form = form_urlencoded::Serializer::new(String::new());
    for (field, value) in body.as_object().into_iter().flatten() {
        if let Some(value) = value.as_str() {
            form.append_pair(field, value);
        } else {
            form.append_key_only(field);
        }
    }
    form.finish().into_bytes()
}
