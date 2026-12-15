use super::{Format, Message, string};
use serde_json::{Value, json};

/// Keep only what CE's IssueMessage, MergeMessage and NoteMessage display.
/// In particular a comment must not carry its parent's description, previous
/// text, email addresses, diff, or membership and reviewer details.
pub(crate) fn snapshot(event: &str, data: &Value) -> Option<Value> {
    let attributes = &data["object_attributes"];
    let action = attributes["action"].as_str()?;
    let (target, item) = match event {
        "issue" | "confidential_issue" if action != "update" => ("issue", attributes),
        // CE 19.6.2 defaults chat_notify_reviewer_change to false.
        "merge_request" if action != "update" => ("merge_request", attributes),
        "note" | "confidential_note" if attributes["system"] != true => {
            let target = match attributes["noteable_type"].as_str()? {
                "Issue" => "issue",
                "MergeRequest" => "merge_request",
                "Commit" => "commit",
                _ => return None,
            };
            (target, &data[target])
        }
        _ => return None,
    };
    if (item["confidential"] == true || attributes["internal"] == true)
        && !event.starts_with("confidential_")
    {
        return None;
    }
    let labels: Vec<_> = data["labels"]
        .as_array()
        .or_else(|| item["labels"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|l| l["title"].as_str())
        .collect();
    let project = &data["project"];
    let user = &data["user"];
    let title = if target == "commit" {
        string(&item["message"])
    } else {
        string(&item["title"])
    };
    let mut snapshot = json!({
        "namespace":project["namespace"],"name":project["name"],"path":project["path_with_namespace"],
        "username":user["username"],"user":user["name"],"user_id":user["id"],
        "target":target,"title":title.lines().next().unwrap_or_default(),"labels":labels,
    });
    if target == "commit" {
        snapshot["sha"] = json!(item["id"].as_str()?);
    } else {
        snapshot["iid"] = json!(item["iid"].as_i64()?);
    }
    if matches!(event, "note" | "confidential_note") {
        snapshot["note_id"] = json!(attributes["id"].as_i64()?);
        snapshot["text"] = attributes["note"].clone();
    } else {
        snapshot["state"] = if matches!(action, "approved" | "unapproved") {
            json!(action)
        } else {
            item["state"].clone()
        };
        if target == "issue" && action == "open" {
            snapshot["text"] = json!(string(&item["description"]));
        }
    }
    Some(snapshot)
}

pub(super) fn labels_match(data: &Value, properties: &Value) -> bool {
    let filter = string(&properties["labels_to_be_notified"]);
    if filter.trim().is_empty() {
        return true;
    }
    let Some(labels) = data["labels"].as_array().filter(|l| !l.is_empty()) else {
        return false;
    };
    let filter = filter.replace('~', "");
    let mut required = filter.split(',').map(str::trim).filter(|s| !s.is_empty());
    let present = |name: &str| labels.iter().any(|label| label == name);
    if properties["labels_to_be_notified_behavior"] == "match_all" {
        required.all(present)
    } else {
        required.any(present)
    }
}

impl Format<'_> {
    pub(super) fn discussion(&self) -> Message {
        let d = self.data;
        let project = self.link(&self.project_name, "");
        let actor = self.text(&format!(
            "{} ({})",
            string(&d["user"]),
            string(&d["username"])
        ));
        let item = self.text(string(&d["title"]));
        let bold = if self.html {
            format!("<b>{item}</b>")
        } else {
            format!("*{item}*")
        };
        let iid = &d["iid"];
        let (target, path) = match string(&d["target"]) {
            "issue" => (format!("issue #{iid}"), format!("/-/issues/{iid}")),
            "merge_request" => (
                format!("merge request !{iid}"),
                format!("/-/merge_requests/{iid}"),
            ),
            _ => {
                let sha = string(&d["sha"]);
                (
                    format!("commit {}", sha.get(..8).unwrap_or(sha)),
                    format!("/-/commit/{sha}"),
                )
            }
        };
        let text = string(&d["text"]);
        let details = if self.markdown {
            text.to_owned()
        } else {
            text.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        let state = string(&d["state"]);
        let mut attachments = Vec::new();
        let (summary, title, context, thread, color) = if let Some(note) = d["note_id"].as_i64() {
            let link = self.link(
                &format!("commented on {target}"),
                &format!("{path}#note_{note}"),
            );
            attachments.push(json!({"text":details,"color":"#334455"}));
            (
                format!("{actor} {link} in {project}: {bold}"),
                format!("{actor} {link}"),
                item,
                target,
                0xfc6d26,
            )
        } else if d["target"] == "issue" {
            let label = format!("#{iid} {item}");
            let link = self.formatted_link(&label, &path);
            if d["text"].is_string() {
                attachments.push(
                    json!({"title":label,"title_link":format!("{}{path}",self.project),
                                        "text":details,"color":"#C95823"}),
                );
            }
            (
                format!("[{project}] Issue {link} {state} by {actor}"),
                format!("Issue {state} by {actor}"),
                link,
                format!("issue {}#{iid}", self.project_name),
                0xc95823,
            )
        } else {
            let link = self.formatted_link(&format!("!{iid} {bold}"), &path);
            (
                format!("{actor} {state} merge request {link} in {project}"),
                format!("Merge request {state} by {actor}"),
                link,
                format!("merge request {}!{iid}", self.project_name),
                0xfc6d26,
            )
        };
        Message {
            pretext: summary.clone(),
            summary,
            attachments,
            thread,
            title,
            subtitle: format!("in {project}"),
            context,
            details,
            color,
        }
    }
}
