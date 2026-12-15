//! Project issue quick actions whose output appears in work item widgets.
//! Run inside the existing issue/notes transaction, after locking the issue.
use super::Context;
use crate::{
    access::{Permission, WebResult, internal},
    sessions::valid_email,
};
use pulldown_cmark::{Event, Parser, Tag};
use regex::Regex;
use sqlx::PgConnection;
use std::{borrow::Cow, sync::LazyLock};

pub(in crate::v4) struct Commands<'a> {
    pub body: Cow<'a, str>,
    actions: Vec<(&'a str, &'a str)>,
}

impl<'a> Commands<'a> {
    pub fn extract(text: &'a str) -> Self {
        let mut actions = Vec::new();
        let mut kept = String::new();
        let mut copied = 0;
        // Only a command at the start of a top-level Markdown paragraph line is
        // actionable. Quoted examples, code spans, HTML and fenced blocks stay intact.
        let mut depth = 0;
        let mut paragraph = false;
        for (event, range) in Parser::new(text).into_offset_iter() {
            match event {
                Event::Start(tag) => {
                    if depth == 0 {
                        paragraph = matches!(tag, Tag::Paragraph);
                    }
                    depth += 1;
                    continue;
                }
                Event::End(_) => {
                    depth -= 1;
                    continue;
                }
                Event::Text(_) if paragraph && depth == 1 => {}
                _ => continue,
            }
            let at = range.start;
            if at < copied || (at > 0 && text.as_bytes()[at - 1] != b'\n') {
                continue;
            }
            let Some(command) = text[at..].strip_prefix('/') else {
                continue;
            };
            let line = command.split_inclusive('\n').next().unwrap_or("");
            let command = line.trim_end();
            let (keyword, args) = command.split_once(' ').unwrap_or((command, ""));
            let Some(name) = ["zoom", "remove_zoom", "add_email", "remove_email"]
                .into_iter()
                .find(|name| keyword.eq_ignore_ascii_case(name))
            else {
                continue;
            };
            kept.push_str(&text[copied..at]);
            copied = at + 1 + line.len();
            if !actions.iter().any(|&(n, _)| n == name) {
                actions.push((name, args.trim()));
            }
        }
        let body = if actions.is_empty() {
            Cow::Borrowed(text)
        } else {
            kept.push_str(&text[copied..]);
            Cow::Owned(kept.trim_end().to_owned())
        };
        Self { body, actions }
    }

    pub async fn apply(
        &self,
        db: &mut PgConnection,
        ctx: &Context,
        iid: i64,
        creating: bool,
    ) -> WebResult<Vec<String>> {
        if self.actions.is_empty() {
            return Ok(Vec::new());
        }
        let issue = ctx.readable_issue_id(db, iid).await?;
        let can_manage = !creating
            && ctx.permission >= Permission::Plan
            && ctx
                .project
                .direct_level
                .max(ctx.project.group_level)
                .is_some_and(|level| level >= 15);
        let mut summary = Vec::new();
        for &(name, args) in &self.actions {
            let mut message = format!("Could not apply {name} command.");
            match name {
                "zoom" if creating || can_manage => {
                    if let Some(url) = zoom_url(args) {
                        let added = sqlx::query(
                            "INSERT INTO issue_zoom_meetings(issue_id,url)
                            VALUES($1,$2) ON CONFLICT DO NOTHING",
                        )
                        .bind(issue)
                        .bind(url)
                        .execute(&mut *db)
                        .await
                        .map_err(internal)?;
                        if added.rows_affected() > 0 {
                            message = "Zoom meeting added".into();
                        }
                    } else {
                        message = "Failed to add a Zoom meeting".into();
                    }
                }
                "remove_zoom" if can_manage => {
                    let removed = sqlx::query("DELETE FROM issue_zoom_meetings WHERE issue_id=$1")
                        .bind(issue)
                        .execute(&mut *db)
                        .await
                        .map_err(internal)?;
                    if removed.rows_affected() > 0 {
                        message = "Zoom meeting removed".into();
                    }
                }
                "add_email" | "remove_email" if can_manage => {
                    let add = name == "add_email";
                    let mut changed = Vec::new();
                    for email in args.split_whitespace().filter(|e| valid_email(e)).take(6) {
                        let sql = if add {
                            "INSERT INTO issue_email_participants(issue_id,email)
                             SELECT $1,$2 WHERE (SELECT count(*) FROM issue_email_participants WHERE issue_id=$1)<10
                             ON CONFLICT DO NOTHING"
                        } else {
                            "DELETE FROM issue_email_participants WHERE issue_id=$1 AND lower(email)=lower($2)"
                        };
                        if sqlx::query(sql)
                            .bind(issue)
                            .bind(email)
                            .execute(&mut *db)
                            .await
                            .map_err(internal)?
                            .rows_affected()
                            > 0
                        {
                            changed.push(email);
                        }
                    }
                    if !changed.is_empty() {
                        let action = if add { "Added" } else { "Removed" };
                        message = format!("{action} {}.", changed.join(", "));
                    }
                }
                _ => {}
            }
            summary.push(message);
        }
        Ok(summary)
    }
}

pub(crate) fn zoom_url(args: &str) -> Option<&str> {
    static ZOOM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"https://(?:[a-zA-Z0-9_-]+\.)?zoom\.us/(?:s|j|my)/\S+").unwrap()
    });
    let candidate = ZOOM.find_iter(args).last()?.as_str();
    (candidate.len() <= 255 && url::Url::parse(candidate).is_ok()).then_some(candidate)
}
