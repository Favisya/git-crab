use super::{super::Configured, Delivery, bots};
use anyhow::Result;
use chrono::SecondsFormat;
use serde_json::{Value, json};
use url::Url;

pub(super) mod discussion;

pub(super) struct Request {
    pub(super) url: Url,
    pub(super) body: Value,
    pub(super) more: bool,
}

fn enabled(value: &Value, default: bool) -> bool {
    value
        .as_bool()
        .or_else(|| value.as_str()?.parse().ok())
        .unwrap_or(default)
}

pub(super) fn notify(data: &Value, properties: &Value) -> bool {
    if data["target"].is_string() {
        return discussion::labels_match(data, properties);
    }
    let default = data["ref"] == data["default_branch"];
    let protected = data["protected"] == true;
    let branch = properties["branches_to_be_notified"]
        .as_str()
        .unwrap_or("default");
    let matches = match branch {
        "all" => true,
        "default" => default,
        "protected" => protected,
        "default_and_protected" => default || protected,
        _ => false,
    };
    if data["tag"] != true && !matches {
        return false;
    }
    let Some(status) = data["status"].as_str() else {
        return true;
    };
    if status == "success" && enabled(&properties["notify_only_broken_pipelines"], true) {
        return false;
    }
    !enabled(
        &properties["notify_only_when_pipeline_status_changes"],
        false,
    ) || matches!(
        (data["previous_status"].as_str(), status),
        (Some("success"), "failed") | (Some("failed"), "success")
    )
}

// Only links created by the formatter may contain chat markup.
fn clean(s: &str) -> String {
    s.replace(['<', '>', '[', ']', '|'], "")
}

fn string(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

struct Message {
    summary: String,
    pretext: String,
    attachments: Vec<Value>,
    thread: String,
    title: String,
    subtitle: String,
    context: String,
    details: String,
    color: u32,
}

struct Format<'a> {
    markdown: bool,
    html: bool,
    project: String,
    project_name: String,
    avatar: String,
    data: &'a Value,
}

impl Format<'_> {
    fn text(&self, value: &str) -> String {
        if self.html {
            crate::web::escape(value)
        } else {
            clean(value)
        }
    }

    fn link(&self, label: &str, path: &str) -> String {
        self.formatted_link(&self.text(label), path)
    }

    fn formatted_link(&self, label: &str, path: &str) -> String {
        let project = &self.project;
        if self.html {
            let url = crate::web::escape(&format!("{project}{path}"));
            format!("<a href=\"{url}\">{label}</a>")
        } else if self.markdown {
            format!("[{label}]({project}{path})")
        } else {
            format!("<{project}{path}|{label}>")
        }
    }

    fn reference(&self) -> (&'static str, String) {
        let (kind, section) = if self.data["tag"] == true {
            ("tag", "tags")
        } else {
            ("branch", "commits")
        };
        let name = string(&self.data["ref"]);
        let path = name
            .split('/')
            .map(|s| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>())
            .collect::<Vec<_>>()
            .join("/");
        (kind, self.link(name, &format!("/-/{section}/{path}")))
    }

    fn push(&self) -> Message {
        let data = self.data;
        let (kind, reference) = self.reference();
        let before = string(&data["before"]);
        let after = string(&data["after"]);
        let compare = self.link("Compare changes", &format!("/-/compare/{before}...{after}"));
        let project = self.link(&self.project_name, "");
        let actor = self.text(string(&data["user"]));
        let mut details = String::new();
        let mut attachments = Vec::new();
        let (title, target) = if before.chars().all(|c| c == '0') {
            (
                format!("{actor} pushed new {kind} {reference}"),
                format!("to {project}"),
            )
        } else if after.chars().all(|c| c == '0') {
            (
                format!("{actor} removed {kind} {}", self.text(string(&data["ref"]))),
                format!("from {project}"),
            )
        } else {
            details = data["commits"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|commit| {
                    let id = string(&commit["id"]);
                    let link = self.link(id.get(..8).unwrap_or(id), &format!("/-/commit/{id}"));
                    format!(
                        "{link}: {} - {}",
                        clean(string(&commit["title"])),
                        clean(string(&commit["author"]))
                    )
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            attachments.push(json!({"text":details,"color":"#334455"}));
            (
                format!("{actor} pushed to {kind} {reference}"),
                format!("of {project} ({compare})"),
            )
        };
        let summary = format!("{title} {target}");
        Message {
            pretext: summary.clone(),
            summary,
            attachments,
            thread: format!("push {}_{}", self.project_name, string(&data["ref"])),
            title,
            subtitle: format!("in {project}"),
            context: compare,
            details,
            color: 0x334455,
        }
    }

    fn pipeline(&self) -> Message {
        let data = self.data;
        let (kind, reference) = self.reference();
        let name = string(&data["name"]);
        let project = self.link(name, "");
        let actor = self.text(&format!(
            "{} ({})",
            string(&data["user"]),
            string(&data["username"])
        ));
        let id = &data["pipeline_id"];
        let jobs = data["failed_jobs"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let suffix = if jobs.is_empty() { "" } else { "/failures" };
        let path = format!("/-/pipelines/{id}{suffix}");
        let link = self.link(&format!("#{id}"), &path);
        let (status, color, embed_color) = if data["status"] == "failed" {
            ("has failed", "danger", 0x8d1300)
        } else if !jobs.is_empty() {
            ("has passed with warnings", "warning", 0x703800)
        } else {
            ("has passed", "good", 0x0d532a)
        };
        let duration = data["duration"].as_u64().unwrap_or(0);
        let mut time = format!("{:02}:{:02}", duration / 60 % 60, duration % 60);
        if duration >= 3600 {
            time = format!("{:02}:{time}", duration / 3600);
        }
        let title = format!("Pipeline {link} of {kind} {reference} by {actor} {status}");
        let summary = format!("{project}: {title} in {time}");
        let sha = string(&data["sha"]);
        let commit = data["commit_title"]
            .as_str()
            .unwrap_or_else(|| sha.get(..8).unwrap_or(sha));
        let mut fields = vec![
            json!({"title":if kind=="tag" {"Tag"} else {"Branch"},"value":reference,"short":true}),
            json!({"title":"Commit","value":self.link(commit,&format!("/-/commit/{sha}")),"short":true}),
        ];
        if !jobs.is_empty() {
            let mut stages = Vec::new();
            let mut links = Vec::new();
            for job in jobs {
                let stage = self.link(string(&job["stage"]), &path);
                if !stages.contains(&stage) {
                    stages.push(stage);
                }
                if links.len() < 10 {
                    links.push(self.link(string(&job["name"]), &format!("/-/jobs/{}", job["id"])));
                }
            }
            if jobs.len() > 10 {
                links.push(self.link(&format!("and {} more", jobs.len() - 10), &path));
            }
            for (label, values) in [("Failed stage", stages), ("Failed job", links)] {
                let plural = if values.len() == 1 { "" } else { "s" };
                fields.push(json!({"title":format!("{label}{plural}"),"value":values.join(", "),"short":true}));
            }
        }
        let attachment = json!({
            "fallback":summary,"color":color,"author_name":actor,"author_icon":self.avatar,
            "title":format!("Pipeline #{id} {status} in {time}"),
            "title_link":format!("{}{path}",self.project),"fields":fields,"footer":clean(name),
            "ts":data["finished_at"]
        });
        Message {
            pretext: String::new(),
            details: summary.clone(),
            summary,
            attachments: vec![attachment],
            thread: format!("pipeline {id}"),
            title,
            subtitle: format!("in {project}"),
            context: format!("in {time}"),
            color: embed_color,
        }
    }
}

impl Message {
    fn teams(&self, project: &str, avatar: &str) -> Value {
        let mut body = vec![
            json!({"type":"TextBlock","text":project,"weight":"bolder","size":"medium"}),
            json!({"type":"ColumnSet","columns":[
                {"type":"Column","width":"auto","items":[{"type":"Image","url":avatar,"size":"medium"}]},
                {"type":"Column","width":"stretch","items":[
                    {"type":"TextBlock","text":self.title,"weight":"bolder","wrap":true},
                    {"type":"TextBlock","text":self.subtitle,"isSubtle":true,"wrap":true},
                    {"type":"TextBlock","text":self.context,"wrap":true}
                ]}
            ]}),
        ];
        if !self.details.is_empty() {
            body.push(json!({"type":"TextBlock","text":self.details,"wrap":true}));
        }
        json!({"type":"message","attachments":[{"contentType":"application/vnd.microsoft.card.adaptive",
            "content":{"type":"AdaptiveCard","msteams":{"width":"Full"},"version":"1.0","body":body}}]})
    }
}

pub(super) fn render(
    delivery: &Delivery,
    config: &Configured,
    origin: &Url,
) -> Result<Option<Request>> {
    let props = &config.properties;
    let data = &delivery.payload;
    let slug = config.slug.as_str();
    if slug == "pushover" {
        // CE Pushover only handles branch pushes, including nondefault branches.
        if delivery.event_type != "push" || delivery.channel_index != 0 {
            return Ok(None);
        }
        let project = origin.join(string(&data["path"]))?;
        return Ok(Some(Request {
            url: bots::endpoint(slug, props, delivery.event_id)?,
            body: bots::pushover(data, props, project.as_str()),
            more: false,
        }));
    }
    if !notify(data, props) {
        return Ok(None);
    }
    let mut webhook = string(&props["webhook"]);
    let mut channels = Vec::new();
    if matches!(slug, "slack" | "mattermost" | "discord") {
        let specific = string(&props[format!("{}_channel", delivery.event_type)]);
        // CE inherits the ordinary channel only after authorizing the
        // confidential event with its own subscription flag.
        let fallback = match delivery.event_type.as_str() {
            "confidential_note" => string(&props["note_channel"]),
            "confidential_issue" => string(&props["issue_channel"]),
            _ => "",
        };
        let names = [specific, fallback, string(&props["channel"])]
            .into_iter()
            .find(|value| !value.trim().is_empty())
            .unwrap_or_default();
        for channel in names.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if !channels.contains(&channel) {
                channels.push(channel);
            }
        }
    }
    if slug == "discord" && !channels.is_empty() {
        webhook = channels[0];
        channels.clear();
    }
    let index = delivery.channel_index as usize;
    if index >= channels.len().max(1) {
        return Ok(None);
    }
    let mut url = if matches!(slug, "matrix" | "telegram") {
        bots::endpoint(slug, props, delivery.event_id)?
    } else if webhook.is_empty() {
        return Ok(None);
    } else {
        Url::parse(webhook)?
    };
    let name = format!("{} / {}", string(&data["namespace"]), string(&data["name"]));
    let format = Format {
        html: slug == "telegram",
        markdown: matches!(
            slug,
            "discord" | "microsoft-teams" | "webex-teams" | "unify-circuit" | "matrix"
        ),
        project: origin.join(string(&data["path"]))?.to_string(),
        project_name: if slug == "telegram" {
            name
        } else {
            clean(&name)
        },
        avatar: format!("{origin}api/v4/users/{}/avatar", data["user_id"]),
        data,
    };
    let m = match delivery.event_type.as_str() {
        "pipeline" => format.pipeline(),
        "push" | "tag_push" => format.push(),
        _ => format.discussion(),
    };
    let body = match slug {
        "slack" | "mattermost" => {
            let mut body =
                json!({"text":m.pretext,"fallback":m.summary,"attachments":m.attachments});
            if let Some(channel) = channels.get(index) {
                body["channel"] = json!(channel);
            }
            if let Some(user) = props["username"].as_str() {
                body["username"] = json!(user);
            }
            body
        }
        "pumble" => json!({"text":m.summary}),
        "matrix" => bots::matrix(&m.summary),
        "telegram" => bots::telegram(&m.summary, props),
        "webex-teams" => json!({"markdown":m.summary}),
        "unify-circuit" => json!({"subject":format.project_name,"text":m.summary,"markdown":true}),
        "hangouts-chat" => {
            url.query_pairs_mut()
                .append_pair("messageReplyOption", "REPLY_MESSAGE_FALLBACK_TO_NEW_THREAD");
            let mut text = m.pretext;
            if let Some(a) = m.attachments.first() {
                if let Some(link) = a["title_link"].as_str() {
                    text.push_str(&format!("\n<{link}|{}>", string(&a["title"])));
                }
                if let Some(body) = a["text"].as_str() {
                    text.push('\n');
                    text.push_str(body);
                }
            }
            json!({"text":text,"thread":{"threadKey":m.thread}})
        }
        "microsoft-teams" => m.teams(&format.project_name, &format.avatar),
        "discord" => {
            if url.scheme() != "https"
                || !matches!(
                    url.host_str(),
                    Some("discord.com" | "canary.discord.com" | "ptb.discord.com")
                )
            {
                return Ok(None);
            }
            let author = if matches!(delivery.event_type.as_str(), "push" | "tag_push") {
                &data["user"]
            } else {
                &data["username"]
            };
            let description: String = format!("{}\n{}", m.pretext, m.details)
                .chars()
                .take(4096)
                .collect();
            json!({"content":"","embeds":[{
                "color":m.color,"timestamp":delivery.created_at.to_rfc3339_opts(SecondsFormat::Secs,true),
                "description":description,"author":{"name":author,"icon_url":format.avatar}
            }]})
        }
        _ => return Ok(None),
    };
    Ok(Some(Request {
        url,
        body,
        more: index + 1 < channels.len(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn push() -> Delivery {
        Delivery {
            id: 1,
            integration_id: 1,
            project_id: Uuid::nil(),
            event_type: "push".into(),
            event_id: Uuid::nil(),
            payload: json!({
                "ref":"main", "default_branch":"main", "tag":false, "protected":false,
                "namespace":"Local User", "name":"Chat", "path":"local/chat",
                "user":"Local User", "username":"local", "user_id":42,
                "before":"a".repeat(40), "after":"b".repeat(40),
                "commits":[{"id":"b".repeat(40),"title":"<title> [bad] | hi","author":"Local User"}]
            }),
            created_at: chrono::Utc::now(),
            attempts: 0,
            channel_index: 0,
            jira_progress: None,
            manual_retry: false,
        }
    }

    fn request(event: &Delivery, slug: &str, properties: Value) -> Request {
        let config = Configured {
            events: json!({}),
            slug: slug.into(),
            properties,
        };
        render(
            event,
            &config,
            &Url::parse("https://forge.invalid").unwrap(),
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn chat_push_uses_ce_message_and_receiver_envelopes() {
        // Same input as the offline CE 19.6.2 chat rendering probes.
        let event = push();
        let props = json!({"webhook":"https://chat.invalid/hooks"});
        let slack = request(&event, "slack", props.clone());
        let pumble = request(&event, "pumble", props.clone());
        assert_eq!(pumble.body, json!({"text":slack.body["text"]}));
        assert_eq!(
            slack.body["attachments"][0]["text"],
            format!(
                "<https://forge.invalid/local/chat/-/commit/{}|bbbbbbbb>: title bad  hi - Local User",
                "b".repeat(40)
            )
        );
        let google = request(&event, "hangouts-chat", props.clone());
        assert_eq!(
            google.url.query(),
            Some("messageReplyOption=REPLY_MESSAGE_FALLBACK_TO_NEW_THREAD")
        );
        assert_eq!(
            google.body["thread"]["threadKey"],
            "push Local User / Chat_main"
        );
        let discord = request(
            &event,
            "discord",
            json!({
                "webhook":"https://discord.com/api/webhooks/main",
                "push_channel":"https://discord.com/api/webhooks/push"
            }),
        );
        assert_eq!(discord.url.path(), "/api/webhooks/push");
        let embed = &discord.body["embeds"][0];
        assert_eq!(embed["color"], 0x334455);
        assert_eq!(embed["author"]["name"], "Local User");
        let webex = request(&event, "webex-teams", props.clone());
        let circuit = request(&event, "unify-circuit", props.clone());
        let summary = embed["description"]
            .as_str()
            .unwrap()
            .lines()
            .next()
            .unwrap();
        assert_eq!(webex.body, json!({"markdown":summary}));
        assert_eq!(
            circuit.body,
            json!({"subject":"Local User / Chat","text":summary,"markdown":true})
        );
        let teams = request(&event, "microsoft-teams", props);
        let card = &teams.body["attachments"][0]["content"];
        assert_eq!(card["type"], "AdaptiveCard");
        let activity = &card["body"][1]["columns"][1]["items"];
        assert_eq!(
            activity[0]["text"],
            "Local User pushed to branch [main](https://forge.invalid/local/chat/-/commits/main)"
        );
        assert!(
            embed["description"]
                .as_str()
                .unwrap()
                .ends_with(card["body"][2]["text"].as_str().unwrap())
        );
    }

    #[test]
    fn pushover_builds_ce_form_only_for_branch_pushes() {
        let mut event = push();
        event.payload["ref"] = json!("feature/x");
        event.payload["total_commits_count"] = json!(24);
        let properties = json!({"api_key":"test-key","user_key":"test-user","priority":"0"});
        let pushed = request(&event, "pushover", properties.clone());
        assert_eq!(
            pushed.url.as_str(),
            "https://api.pushover.net/1/messages.json"
        );
        let form = bots::encode_form(&pushed.body);
        let fields =
            url::form_urlencoded::parse(&form).collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(
            fields["message"],
            "Local User push to branch \"feature/x\".\nTotal commits count: 24"
        );
        assert_eq!(fields["title"], "Local User / Chat");
        assert_eq!(fields["url_title"], "See project Local User / Chat");
        assert_eq!(fields["priority"], "0");
        assert!(!fields.contains_key("sound"));
        let mut config = Configured {
            events: json!({}),
            slug: "pushover".into(),
            properties,
        };
        config.properties["sound"] = json!("bike");
        event.payload["after"] = json!("0".repeat(40));
        event.payload["total_commits_count"] = json!(0);
        let deleted = request(&event, "pushover", config.properties.clone());
        assert_eq!(deleted.body["sound"], "bike");
        assert_eq!(
            deleted.body["message"],
            "Local User deleted branch \"feature/x\"."
        );
        event.event_type = "tag_push".into();
        assert!(
            render(
                &event,
                &config,
                &Url::parse("https://forge.invalid").unwrap()
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn chat_notifications_follow_ref_and_pipeline_transition_settings() {
        let mut event = push();
        let mut settings = json!({"branches_to_be_notified":"protected"});
        assert!(!notify(&event.payload, &settings));
        event.payload["tag"] = json!(true);
        event.payload["ref"] = json!("v1");
        event.payload["before"] = json!("0".repeat(40));
        event.event_type = "tag_push".into();
        settings["webhook"] = json!("https://chat.invalid/tag");
        let tag = request(&event, "slack", settings.clone());
        assert_eq!(tag.body["attachments"], json!([]));
        assert!(
            tag.body["text"]
                .as_str()
                .unwrap()
                .contains("pushed new tag <https://forge.invalid/local/chat/-/tags/v1|v1>")
        );
        event.payload["tag"] = json!(false);
        event.payload["protected"] = json!(true);
        event.payload["status"] = json!("success");
        assert!(!notify(&event.payload, &settings));
        settings["notify_only_broken_pipelines"] = json!(false);
        settings["notify_only_when_pipeline_status_changes"] = json!(true);
        assert!(!notify(&event.payload, &settings));
        event.payload["previous_status"] = json!("failed");
        assert!(notify(&event.payload, &settings));
        event.payload["status"] = json!("failed");
        assert!(!notify(&event.payload, &settings));
        event.payload["previous_status"] = json!("success");
        assert!(notify(&event.payload, &settings));
    }
}
