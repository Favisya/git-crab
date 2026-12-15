use super::catalog::invalid;
use crate::{
    App,
    access::Permission,
    ci::remote,
    repository::Repo,
    v4::{input::WriteResult, review_changes, webhooks::REQUEST_BODY_LIMIT},
};
use anyhow::{Context, Result, ensure};
use axum::{Json, http::StatusCode};
use serde_json::{Value, json};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};
use tokio::{io::AsyncWriteExt, net::TcpStream};
use url::{Host, Url};
use uuid::Uuid;

// Irker speaks unauthenticated, unencrypted TCP. HTTP origin exceptions
// never authorize it. Only explicit numeric sockets are accepted. No DNS.
fn destination(properties: &Value, trusted: &str) -> Option<SocketAddr> {
    let host = properties["server_host"].as_str().unwrap_or_default();
    let ip = match host {
        "" | "localhost" => IpAddr::V4(Ipv4Addr::LOCALHOST),
        _ => host.parse().ok()?,
    };
    let port = match &properties["server_port"] {
        Value::Null => 6659,
        number => u16::try_from(number.as_u64()?).ok()?,
    };
    let target = SocketAddr::new(ip, port);
    let mut matched = false;
    for entry in trusted.split(',') {
        let address: SocketAddr = entry.trim().parse().ok()?;
        if address.port() == 0 || !remote::allowed(address.ip(), true) {
            return None;
        }
        matched |= address == target;
    }
    matched.then_some(target)
}

fn endpoint(properties: &Value) -> Option<SocketAddr> {
    destination(properties, &std::env::var("FORGE_IRKER_SERVERS").ok()?)
}

fn channels(properties: &Value) -> WriteResult<Vec<String>> {
    let recipients = properties["recipients"].as_str().unwrap_or_default();
    if recipients.is_empty() {
        return Err(invalid("recipients", "can't be blank"));
    }
    if recipients.trim().is_empty() {
        let message =
            r#"Failed to update integration. {:recipients=>["are all invalid", "can't be blank"]}"#;
        return Err((StatusCode::BAD_REQUEST, Json(json!({"message":message}))).into());
    }
    // Both fields are visible in GET. Reject IRC passwords and control
    // characters before either can become a stored public setting.
    for field in ["recipients", "default_irc_uri"] {
        for entry in properties[field]
            .as_str()
            .unwrap_or_default()
            .split_ascii_whitespace()
        {
            let decoded = percent_encoding::percent_decode_str(entry).decode_utf8_lossy();
            if decoded.contains('?')
                || decoded.chars().any(char::is_control)
                || decoded.split_once("//").is_some_and(|(_, tail)| {
                    tail.split('/').next().is_some_and(|s| s.contains('@'))
                })
            {
                return Err(invalid(field, "is invalid"));
            }
        }
    }
    let base = properties["default_irc_uri"]
        .as_str()
        .and_then(|s| Url::parse(s).ok())
        .and_then(|u| u.join("/").ok());
    let mut output = Vec::new();
    // Joining a long default URI to many short names must remain bounded.
    let mut remaining = REQUEST_BODY_LIMIT / 5;
    for entry in recipients.split_ascii_whitespace() {
        let Some(url) = Url::parse(entry)
            .ok()
            .or_else(|| base.as_ref()?.join(entry).ok())
        else {
            continue;
        };
        if !matches!(url.scheme(), "irc" | "ircs") || url.host_str().is_none() {
            continue;
        }
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() {
            return Err(invalid("recipients", "is invalid"));
        }
        let valid_host = match Host::parse(url.host_str().unwrap_or_default()) {
            Ok(Host::Ipv4(ip)) => remote::allowed(ip.into(), false),
            Ok(Host::Ipv6(ip)) => remote::allowed(ip.into(), false),
            Ok(Host::Domain(host)) => !matches!(
                host.trim_end_matches('.'),
                "localhost" | "metadata.google.internal"
            ),
            Err(_) => false,
        };
        if !valid_host {
            return Err(invalid("recipients", "is invalid"));
        }
        remaining = remaining
            .checked_sub(url.as_str().len())
            .ok_or_else(|| invalid("recipients", "is too long"))?;
        output.push(url.to_string());
    }
    if output.is_empty() {
        return Err(invalid("recipients", "are all invalid"));
    }
    Ok(output)
}

pub(super) fn validate(properties: &mut Value) -> WriteResult<()> {
    channels(properties)?;
    if let Some(raw) = properties["server_port"].as_str() {
        let port = raw
            .parse::<u16>()
            .ok()
            .filter(|v| *v != 0)
            .ok_or_else(|| invalid("server_port", "is invalid"))?;
        properties["server_port"] = json!(port);
    }
    endpoint(properties)
        .ok_or_else(|| invalid("server_host", "is not an approved irker server"))?;
    Ok(())
}

fn text(field: &Value) -> Result<&str> {
    let value = field.as_str().context("missing irker push field")?;
    ensure!(
        !value.chars().any(char::is_control),
        "invalid irker message"
    );
    Ok(value)
}

fn sha(field: &Value) -> Result<&str> {
    let id = text(field)?;
    ensure!(
        matches!(id.len(), 40 | 64) && id.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid push SHA"
    );
    Ok(id)
}

fn frames(payload: &Value, to: &[String], color: bool, parent: Option<&str>) -> Result<Vec<u8>> {
    let paint = |prefix: &str, s: &str| {
        if color {
            format!("{prefix}{s}\x0f")
        } else {
            s.to_owned()
        }
    };
    let name = paint("\x0304", text(&payload["repository"]["name"])?);
    let branch = text(&payload["ref"])?
        .strip_prefix("refs/heads/")
        .context("missing push branch")?;
    let branch = paint("\x0305", branch);
    let user = text(&payload["user_name"])?;
    let base = text(&payload["project"]["web_url"])?;
    let before = sha(&payload["before"])?;
    let after = sha(&payload["after"])?;
    let mut bytes = Vec::new();
    let mut push = |message: Option<String>| -> Result<()> {
        serde_json::to_writer(&mut bytes, &json!({"to":to,"privmsg":message}))?;
        bytes.push(b'\n');
        ensure!(bytes.len() <= REQUEST_BODY_LIMIT, "irker message too large");
        Ok(())
    };
    // CE's worker emits a null branch message for ordinary updates.
    let created = before.bytes().all(|c| c == b'0');
    push(if created {
        let url = paint("\x0302\x1f", &format!("{base}/-/branches"));
        Some(format!(
            "[{name}] {user} has created a new branch {branch}: {url}"
        ))
    } else if after.bytes().all(|c| c == b'0') {
        Some(format!("[{name}] {user} has deleted the branch {branch}"))
    } else {
        None
    })?;
    let count = payload["total_commits_count"]
        .as_u64()
        .context("missing commit count")?;
    if count > 0 {
        let from = parent
            .unwrap_or(before)
            .get(..8)
            .context("missing parent hash")?;
        let url = paint(
            "\x0302\x1f",
            &format!("{base}/-/compare/{from}...{}", &after[..8]),
        );
        let plural = if count == 1 { "" } else { "s" };
        let total = paint("\x02", &count.to_string());
        push(Some(format!(
            "[{name}] {user} pushed {total} new commit{plural} to {branch}: {url}"
        )))?;
        for commit in payload["commits"]
            .as_array()
            .context("missing commits")?
            .iter()
            .take(3)
        {
            let short = paint("\x0314", &sha(&commit["id"])?[..8]);
            let title = text(&commit["title"])?;
            let author = text(&commit["author"]["name"])?;
            let n: usize = ["added", "modified", "removed"]
                .into_iter()
                .filter_map(|field| commit[field].as_array())
                .map(Vec::len)
                .sum();
            let plural = if n == 1 { "" } else { "s" };
            let files = paint("\x0312", &format!("{n} file{plural}"));
            push(Some(format!(
                "{name}/{branch} {short} {author} ({files}): {title}"
            )))?;
        }
    }
    Ok(bytes)
}

pub(super) async fn send(
    app: &App,
    project: Uuid,
    properties: &Value,
    payload: &Value,
) -> Result<()> {
    let Some(address) = endpoint(properties) else {
        return Ok(());
    };
    let to = channels(properties).map_err(|_| anyhow::anyhow!("invalid irker recipients"))?;
    let parent = if sha(&payload["before"])?.bytes().all(|c| c == b'0')
        && payload["total_commits_count"].as_u64().unwrap_or_default() > 0
    {
        let id = sha(&payload["commits"][0]["id"])?;
        let repo = Repo::authorized(app, String::new(), project, Permission::Read)
            .map_err(|e| anyhow::anyhow!(e.1))?;
        review_changes::first_parent(&repo, id)
            .await
            .map_err(|e| anyhow::anyhow!(e.1))?
    } else {
        None
    };
    let bytes = frames(
        payload,
        &to,
        properties["colorize_messages"] == true,
        parent.as_deref(),
    )?;
    tokio::time::timeout(Duration::from_secs(8), async {
        let mut stream = TcpStream::connect(address).await?;
        stream.write_all(&bytes).await?;
        stream.shutdown().await
    })
    .await??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn irker_requires_an_exact_numeric_endpoint_even_for_local_servers() {
        let local = json!({"server_host":"127.0.0.1","server_port":6659});
        assert_eq!(
            destination(&local, "127.0.0.1:6659"),
            "127.0.0.1:6659".parse().ok()
        );
        for list in [
            "",
            "127.0.0.1:6660",
            "127.0.0.2:6659",
            "localhost:6659",
            "/tmp/irker",
            "127.0.0.1:6659,169.254.169.254:6659",
        ] {
            assert!(destination(&local, list).is_none());
        }
        for host in [
            "irc.invalid",
            "/tmp/irker",
            "169.254.169.254",
            "::ffff:169.254.169.254",
        ] {
            let properties = json!({"server_host":host});
            assert!(destination(&properties, "127.0.0.1:6659").is_none());
        }
        assert!(destination(&json!({"server_host":"::1"}), "[::1]:6659").is_some());
    }

    #[test]
    fn irker_handles_full_and_relative_channels_without_exposing_passwords() {
        let properties = json!({"default_irc_uri":"ircs://irc.invalid:6697/","recipients":"#room nick,isnick irc://other.invalid/plain"});
        assert_eq!(
            channels(&properties).ok().unwrap(),
            [
                "ircs://irc.invalid:6697/#room",
                "ircs://irc.invalid:6697/nick,isnick",
                "irc://other.invalid/plain"
            ]
        );
        for name in [
            "#room",
            "https://irc.invalid/chan",
            "irc://user:pass@irc.invalid/chan",
            "irc://irc.invalid/chan?key=x",
            "irc://irc.invalid/#room%3Fkey=x",
            "irc://127.0.0.1/private",
            "irc://[::1]/private",
        ] {
            assert!(channels(&json!({"recipients":name})).is_err());
        }
    }

    #[test]
    fn irker_preserves_the_branch_frame_colors_and_three_commit_limit() {
        let commit = json!({"id":"b".repeat(40),"title":"Add fixture","author":{"name":"Author"},"added":["a"]});
        let mut event = json!({
            "ref":"refs/heads/topic/deep", "user_name":"User", "repository":{"name":"Repo"},
            "project":{"web_url":"BASE"}, "before":"c".repeat(40), "after":"b".repeat(40),
            "total_commits_count":5,"commits":vec![commit;5]
        });
        let lines = |event: &Value, color, parent| {
            let data = frames(event, &["irc://irc.invalid/#chan".into()], color, parent).unwrap();
            String::from_utf8(data)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap()["privmsg"].clone())
                .collect::<Vec<_>>()
        };
        let update = lines(&event, false, None);
        assert_eq!(update.len(), 5);
        assert!(update[0].is_null());
        assert_eq!(
            update[1],
            "[Repo] User pushed 5 new commits to topic/deep: BASE/-/compare/cccccccc...bbbbbbbb"
        );
        assert_eq!(
            update[2],
            "Repo/topic/deep bbbbbbbb Author (1 file): Add fixture"
        );
        event["before"] = json!("0".repeat(40));
        let created = lines(&event, true, Some("aaaaaaaa"));
        assert_eq!(
            created[0],
            "[\x0304Repo\x0f] User has created a new branch \x0305topic/deep\x0f: \x0302\x1fBASE/-/branches\x0f"
        );
        assert!(
            created[1]
                .as_str()
                .unwrap()
                .ends_with("aaaaaaaa...bbbbbbbb\x0f")
        );
        event["after"] = event["before"].take();
        event["before"] = json!("b".repeat(40));
        event["total_commits_count"] = json!(0);
        assert_eq!(
            lines(&event, false, None),
            [json!("[Repo] User has deleted the branch topic/deep")]
        );
    }
}
