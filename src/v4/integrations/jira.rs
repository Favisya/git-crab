//! Jira issues, as distinct from the separate Jira Cloud application.
//!
//! The renderer gets Links, never the API account. A delivery obtains its
//! Client from the current effective setting after checking event authority.
mod transport;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};
use std::collections::HashSet;
use url::Url;

pub(super) async fn validate(
    remote: &crate::ci::remote::Fetch,
    properties: &mut Value,
) -> Result<()> {
    normalize(properties)?;
    for key in ["url", "api_url"] {
        if let Some(raw) = properties[key].as_str() {
            remote
                .webhook_url(raw)
                .await
                .with_context(|| format!("invalid {key}"))?;
        }
    }
    Ok(())
}

const SELF_MANAGED: &str =
    "eyJpIjoiYjM0MTA4MzUyYTYxNDVkY2IwMzVjOGQ3ZWQ3NzMwM2QiLCJwIjoianN3LWdpdGxhYlNNLWludCJ9";

fn configured(raw: &str) -> Result<Url> {
    ensure!(
        raw.chars().count() <= 2048 && !raw.chars().any(char::is_control) && !raw.contains('\\'),
        "invalid Jira URL"
    );
    ensure!(
        raw.split_once("://")
            .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("https")
                || scheme.eq_ignore_ascii_case("http")),
        "invalid Jira URL"
    );
    let url = Url::parse(raw).context("invalid Jira URL")?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        "invalid Jira URL"
    );
    Ok(url)
}

fn optional<'a>(fields: &'a Value, key: &str) -> Result<&'a str> {
    match &fields[key] {
        Value::String(s) => Ok(s),
        Value::Null => Ok(""),
        _ => bail!("invalid Jira field {key}"),
    }
}

// This only normalizes input. The caller must enforce webhook URL policy at
// configuration time and recheck it at delivery for both configured URLs.
pub(super) fn normalize(fields: &mut Value) -> Result<()> {
    for name in ["url", "api_url"] {
        let raw = optional(fields, name)?;
        if name == "api_url" && raw.trim().is_empty() {
            fields[name] = Value::Null;
            continue;
        }
        configured(raw).with_context(|| format!("invalid {name}"))?;
        fields[name] = json!(raw.strip_suffix('/').unwrap_or(raw));
    }
    let kind = match &fields["jira_auth_type"] {
        Value::Null => 0,
        Value::String(s) => s.parse::<u64>().context("invalid jira_auth_type")?,
        n => n.as_u64().context("invalid jira_auth_type")?,
    };
    fields["jira_auth_type"] = json!(kind);
    let username = optional(fields, "username")?;
    let password = optional(fields, "password")?;
    ensure!(
        username.chars().count() <= 2048 && !username.chars().any(char::is_control),
        "invalid Jira username"
    );
    ensure!(
        !password.trim().is_empty()
            && password.chars().count() <= 2048
            && !password.chars().any(char::is_control),
        "invalid Jira password"
    );
    match kind {
        0 => ensure!(!username.trim().is_empty(), "missing Jira username"),
        1 => ensure!(
            !cloud(&configured(optional(fields, "url")?)?),
            "Jira Cloud does not support personal access tokens"
        ),
        2 => ensure!(
            !optional(fields, "api_url")?.is_empty(),
            "missing Jira API URL"
        ),
        _ => bail!("invalid jira_auth_type"),
    }
    let mut keys = vec![];
    if !fields["project_keys"].is_null() {
        let mut seen = HashSet::new();
        for entry in fields["project_keys"]
            .as_array()
            .context("invalid Jira project_keys")?
        {
            let key = entry.as_str().context("invalid Jira project key")?.trim();
            if !key.is_empty() && seen.insert(key) {
                keys.push(key);
            }
        }
    }
    fields["project_keys"] = json!(keys);
    fields["issues_enabled"] = json!(match &fields["issues_enabled"] {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(s) => !matches!(
            s.to_ascii_lowercase().as_str(),
            "" | "0" | "f" | "false" | "off"
        ),
        _ => bail!("invalid Jira issues_enabled"),
    });
    let ids = optional(fields, "jira_issue_transition_id")?;
    // The pinned CE validator accepts any string with a digit. Match its
    // extraction order and keep the original string for REST round trips.
    ensure!(
        ids.trim().is_empty() || ids.bytes().any(|b| b.is_ascii_digit()),
        "invalid Jira transition list"
    );
    Links::new(fields)?;
    Ok(())
}

fn cloud(url: &Url) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|host| host.ends_with(".atlassian.net"))
}

fn identifier(s: &str) -> bool {
    !matches!(s, "" | "." | "..")
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

pub(super) struct Links {
    pub project: String,
    pub issues: String,
    #[cfg(test)]
    pub new_issue: String,
    pattern: Regex,
}

impl Links {
    pub(super) fn new(fields: &Value) -> Result<Self> {
        let prefix = optional(fields, "jira_issue_prefix")?;
        let custom = optional(fields, "jira_issue_regex")?;
        for (name, value) in [("jira_issue_prefix", prefix), ("jira_issue_regex", custom)] {
            ensure!(value.chars().count() <= 255, "invalid {name}");
        }
        let body = if custom.trim().is_empty() {
            r"[A-Z][A-Z_0-9]+-[0-9]+"
        } else {
            custom
        };
        // Prefix is a pattern too. Preserve its whitespace. CE does not
        // require a word boundary after the number, even before a letter.
        let pattern = RegexBuilder::new(&format!(r"(?-u:\b){prefix}(?P<issue>{body})"))
            .size_limit(1024 * 1024)
            .build()
            .map_err(|_| {
                if RegexBuilder::new(prefix)
                    .size_limit(1024 * 1024)
                    .build()
                    .is_err()
                {
                    anyhow::anyhow!("invalid jira_issue_prefix")
                } else {
                    anyhow::anyhow!("invalid jira_issue_regex")
                }
            })?;
        let web = configured(optional(fields, "url")?)?;
        let path = |suffix: &str| {
            let mut url = web.clone();
            let pairs: Vec<_> = web
                .query_pairs()
                .filter(|(k, _)| k != "atlOrigin")
                .collect();
            let value = format!("{}{suffix}", web.path().trim_end_matches('/'));
            url.set_path(&value);
            url.set_query(None);
            url.query_pairs_mut()
                .extend_pairs(pairs)
                .append_pair("atlOrigin", SELF_MANAGED);
            let s = url.to_string();
            if value.is_empty() {
                s.replacen("/?", "?", 1)
            } else {
                s
            }
        };
        Ok(Self {
            project: path(""),
            issues: path("/browse/:id"),
            #[cfg(test)]
            new_issue: path("/secure/CreateIssue!default.jspa"),
            pattern,
        })
    }

    // Called only for plain text nodes outside links and code. Use the same
    // key for display and worker routing, without including the prefix.
    pub(super) fn references<'s>(
        &'s self,
        text: &'s str,
    ) -> impl Iterator<Item = (regex::Match<'s>, &'s str)> + 's {
        self.pattern.captures_iter(text).filter_map(|captures| {
            let whole = captures.get(0)?;
            let key = captures.name("issue")?.as_str();
            identifier(key).then_some((whole, key))
        })
    }

    pub(super) fn issue_url(&self, key: &str) -> Option<String> {
        if !identifier(key) {
            return None;
        }
        let (prefix, query) = self.issues.rsplit_once("/browse/:id")?;
        Some(format!("{prefix}/browse/{key}{query}"))
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Cursor {
    issue: Option<String>,
    transitions: usize,
    started: bool,
    commented: bool,
}

impl Cursor {
    fn check(&mut self, issue: &str) -> Result<()> {
        ensure!(
            self.issue.get_or_insert_with(|| issue.to_owned()).as_str() == issue,
            "Jira key was reassigned"
        );
        Ok(())
    }
}

// No Debug or Serialize for Client. The authorization header stays out of
// the database queue and out of any diagnostic for a failed remote call.
pub(super) struct Client {
    pub(super) progress: Cursor,
    api: Url,
    authorization: String,
    comments: bool,
    commits: bool,
    merge_requests: bool,
    transitions: Vec<String>,
    automatic: bool,
}

pub(super) enum Request {
    Get,
    Post(Value),
    Put(Value),
}

// Transport must use a pinned, non-redirecting webhook request, accepting only
// successful statuses and complete bounded JSON on GET. A failed read cannot
// be replaced with an empty document, or a duplicate write may occur.
pub(super) trait Transport {
    async fn send(&self, url: Url, authorization: &str, request: Request) -> Result<Value>;
}

pub(super) struct Mention<'a> {
    pub kind: &'a str,
    pub title: &'a str,
    pub url: &'a str,
    pub author: &'a str,
    pub author_url: &'a str,
    pub project: &'a str,
    pub project_url: &'a str,
    pub branch: Option<(&'a str, &'a str)>,
    pub icon: &'a str,
}

struct Link<'a> {
    url: &'a str,
    title: String,
    comment: String,
    resolved: bool,
    icon: &'a str,
}

fn id(value: &Value) -> Result<String> {
    let s = match value {
        Value::String(s) => s.clone(),
        Value::Number(n) if n.is_u64() => n.to_string(),
        _ => bail!("invalid Jira resource identifier"),
    };
    ensure!(identifier(&s), "invalid Jira resource identifier");
    Ok(s)
}

fn resolved(issue: &Value) -> Result<bool> {
    let fields = issue["fields"].as_object().context("missing Jira fields")?;
    match fields.get("resolution") {
        None | Some(Value::Null | Value::Bool(false)) => Ok(false),
        Some(Value::Object(obj)) => Ok(!obj.is_empty()),
        Some(Value::String(s)) => Ok(!s.trim().is_empty()),
        Some(Value::Bool(true)) => Ok(true),
        _ => bail!("invalid Jira resolution"),
    }
}

impl Client {
    // Called with decrypted, validated properties. Never trust a Jira
    // response's self URL, including under issue and remotelink objects.
    pub(super) fn new(fields: &Value, events: &Value) -> Result<Self> {
        let raw = optional(fields, "api_url")?;
        let raw = if raw.trim().is_empty() {
            optional(fields, "url")?
        } else {
            raw
        };
        let mut api = configured(raw)?;
        api.set_query(None);
        let token = optional(fields, "password")?;
        ensure!(
            !token.trim().is_empty() && !token.chars().any(char::is_control),
            "invalid Jira password"
        );
        let authorization = match fields["jira_auth_type"].as_u64() {
            Some(0) => {
                let username = optional(fields, "username")?.trim();
                ensure!(!username.is_empty(), "missing Jira username");
                format!("Basic {}", STANDARD.encode(format!("{username}:{token}")))
            }
            Some(1 | 2) => format!("Bearer {token}"),
            _ => bail!("invalid jira_auth_type"),
        };
        let transitions = optional(fields, "jira_issue_transition_id")?
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let flag = |name: &str| events[name].as_bool().unwrap_or(true);
        Ok(Self {
            api,
            authorization,
            progress: Cursor::default(),
            comments: flag("comment_on_event_enabled"),
            commits: flag("commit_events"),
            merge_requests: flag("merge_requests_events"),
            transitions,
            automatic: fields["jira_issue_transition_automatic"] == true,
        })
    }

    fn endpoint(&self, segments: &[&str]) -> Result<Url> {
        ensure!(
            segments.iter().all(|s| identifier(s)),
            "invalid Jira resource identifier"
        );
        let mut url = self.api.clone();
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("invalid Jira endpoint"))?
            .pop_if_empty()
            .extend(["rest", "api", "2"])
            .extend(segments);
        Ok(url)
    }

    pub(super) async fn server_info(&self, http: &impl Transport) -> Result<bool> {
        let data = http
            .send(
                self.endpoint(&["serverInfo"])?,
                &self.authorization,
                Request::Get,
            )
            .await?;
        ensure!(
            data.as_object().is_some_and(|v| !v.is_empty()),
            "invalid Jira server information"
        );
        Ok(cloud(&self.api) || data["deploymentType"] == "Cloud")
    }

    pub(super) async fn deployment(&self, http: &impl Transport) -> &'static str {
        // CE falls back to the configured site when ServerInfo is unavailable.
        let result =
            tokio::time::timeout(std::time::Duration::from_secs(3), self.server_info(http)).await;
        if result
            .ok()
            .and_then(Result::ok)
            .unwrap_or_else(|| cloud(&self.api))
        {
            "cloud"
        } else {
            "server"
        }
    }

    #[cfg(test)]
    pub(super) async fn test_connection(&self, http: &impl Transport) -> Result<()> {
        self.server_info(http).await?;
        let data = http
            .send(
                self.endpoint(&["myself"])?,
                &self.authorization,
                Request::Get,
            )
            .await?;
        ensure!(
            data.as_object().is_some_and(|v| !v.is_empty()),
            "invalid Jira identity"
        );
        Ok(())
    }

    async fn find(&self, http: &impl Transport, key: &str, expand: bool) -> Result<Value> {
        let mut url = self.endpoint(&["issue", key])?;
        if expand {
            url.set_query(Some("expand=transitions"));
        }
        let issue = http.send(url, &self.authorization, Request::Get).await?;
        id(&issue["id"])?;
        ensure!(issue["fields"].is_object(), "invalid Jira issue");
        Ok(issue)
    }

    pub(super) async fn mention(
        &mut self,
        http: &impl Transport,
        key: &str,
        entity: Mention<'_>,
    ) -> Result<()> {
        ensure!(
            matches!(
                entity.kind,
                "commit" | "merge request" | "issue" | "work item" | "note" | "snippet"
            ),
            "invalid Jira mention type"
        );
        if (entity.kind == "commit" && !self.commits)
            || (entity.kind == "merge request" && !self.merge_requests)
        {
            return Ok(());
        }
        let issue = self.find(http, key, false).await?;
        let resuming = self.progress.issue.is_some();
        self.progress.check(&id(&issue["id"])?)?;
        let comments = &issue["fields"]["comment"];
        if !comments.is_null() {
            let marker = format!("|{}]", entity.url);
            for item in comments["comments"]
                .as_array()
                .context("invalid Jira comments")?
            {
                if item["body"]
                    .as_str()
                    .context("invalid Jira comment body")?
                    .contains(&marker)
                {
                    if !resuming {
                        return Ok(());
                    }
                    // A retry after the comment may still owe the remote link.
                    self.progress.commented = true;
                    break;
                }
            }
        }
        let branch = entity
            .branch
            .map(|(branch, url)| format!(" on branch [{branch}|{url}]"))
            .unwrap_or_default();
        let message = format!(
            "[{}|{}] mentioned this issue in [a {}|{}] of [{}|{}]{}:{{quote}}{}{{quote}}",
            entity.author,
            entity.author_url,
            entity.kind,
            entity.url,
            entity.project,
            entity.project_url,
            branch,
            entity.title.trim_end_matches(['\n', '\r'])
        );
        let mut name = entity.kind.to_owned();
        if let Some(first) = name.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        self.publish(
            http,
            &id(&issue["id"])?,
            Link {
                url: entity.url,
                title: format!("{name} - {}", entity.title),
                comment: message,
                resolved: false,
                icon: entity.icon,
            },
        )
        .await
    }

    pub(super) async fn close(
        &mut self,
        http: &impl Transport,
        key: &str,
        sha: &str,
        url: &str,
        icon: &str,
    ) -> Result<()> {
        // A failed response can follow a successful intermediate transition.
        // On retry ask Jira which steps are possible from its current state.
        let pending = self
            .transitions
            .get(self.progress.transitions..)
            .unwrap_or_default();
        let reconcile = !self.automatic && self.progress.started && pending.len() > 1;
        let issue = self.find(http, key, self.automatic || reconcile).await?;
        let issue_id = id(&issue["id"])?;
        self.progress.check(&issue_id)?;
        let current = if resolved(&issue)? {
            if !self.progress.started {
                return Ok(());
            }
            // The final transition took effect even if its response was lost.
            issue
        } else {
            let issue_key = id(&issue["key"])?;
            let transitions = if self.automatic {
                let Some(done) = issue["transitions"].as_array().and_then(|values| {
                    values
                        .iter()
                        .find(|t| t["to"]["statusCategory"]["key"] == "done")
                }) else {
                    return Ok(());
                };
                vec![id(&done["id"])?]
            } else {
                self.transitions.clone()
            };
            if transitions.is_empty() {
                return Ok(());
            }
            if reconcile {
                let position = |response: &Value| {
                    let available = response["transitions"].as_array()?;
                    pending[..2].iter().position(|step| {
                        available
                            .iter()
                            .any(|t| id(&t["id"]).is_ok_and(|s| s == *step))
                    })
                };
                // Some Jira installations omit the workflow from the expanded
                // issue or return unrelated steps. Ask the issue's own endpoint
                // before replaying a write whose response was lost.
                let next = match position(&issue) {
                    Some(index) => index,
                    None => {
                        let steps = http
                            .send(
                                self.endpoint(&["issue", &issue_id, "transitions"])?,
                                &self.authorization,
                                Request::Get,
                            )
                            .await?;
                        position(&steps).context("cannot reconcile Jira workflow")?
                    }
                };
                if next == 1 {
                    self.progress.transitions += 1;
                }
            }
            for step in transitions.into_iter().skip(self.progress.transitions) {
                let path = self.endpoint(&["issue", &issue_id, "transitions"])?;
                self.progress.started = true;
                http.send(
                    path,
                    &self.authorization,
                    Request::Post(json!({"transition":{"id":step}})),
                )
                .await?;
                self.progress.transitions += 1;
            }
            let current = self.find(http, &issue_key, false).await?;
            ensure!(
                id(&current["id"])? == issue_id,
                "Jira issue changed during transition"
            );
            if !resolved(&current)? {
                return Ok(());
            }
            current
        };
        let marker = format!("|{url}]");
        if current["fields"]["comment"]["comments"]
            .as_array()
            .is_some_and(|comments| {
                comments
                    .iter()
                    .any(|c| c["body"].as_str().is_some_and(|s| s.contains(&marker)))
            })
        {
            self.progress.commented = true;
        }
        self.publish(
            http,
            &issue_id,
            Link {
                url,
                title: format!("Solved by commit {sha}."),
                comment: format!("Issue solved with [{sha}|{url}]."),
                resolved: true,
                icon,
            },
        )
        .await
    }

    async fn publish(&mut self, http: &impl Transport, issue: &str, link: Link<'_>) -> Result<()> {
        let path = self.endpoint(&["issue", issue, "remotelink"])?;
        let existing = http
            .send(path.clone(), &self.authorization, Request::Get)
            .await?;
        let mut found = None;
        for row in existing.as_array().context("invalid Jira remote links")? {
            if row["object"]["url"]
                .as_str()
                .context("invalid Jira remote link")?
                == link.url
            {
                if !link.resolved {
                    return Ok(());
                }
                found = Some(id(&row["id"])?);
                break;
            }
        }
        let body = json!({"GlobalID":"GitLab","relationship":"mentioned on","object":{
            "url":link.url,"title":link.title,"status":{"resolved":link.resolved},
            "icon":{"title":"GitLab","url16x16":link.icon}
        }});
        if let Some(found) = found {
            let target = self.endpoint(&["issue", issue, "remotelink", &found])?;
            http.send(target, &self.authorization, Request::Put(body))
                .await?;
        } else {
            if self.comments && !self.progress.commented {
                let comment = self.endpoint(&["issue", issue, "comment"])?;
                http.send(
                    comment,
                    &self.authorization,
                    Request::Post(json!({"body":link.comment})),
                )
                .await?;
                self.progress.commented = true;
            }
            http.send(path, &self.authorization, Request::Post(body))
                .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
