use super::service::{blocked_host, text, validation_result};
use crate::{
    App,
    v4::{input::WriteResult, webhooks},
};
use anyhow::{Context, Result};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;
use url::Url;

const SITE: &str = "datadoghq.com";
const VISIBILITY: &str = "datadog_ci_visibility";
const ARCHIVE: &str = "archive_trace_events";

pub(super) fn disabled(properties: &mut Value) {
    properties["datadog_site"] = json!(SITE);
    properties[VISIBILITY] = json!(false);
    properties[ARCHIVE] = json!(false);
}

pub(super) fn configure(props: &mut Value, events: &mut Value, first_save: bool) {
    if props["datadog_site"].is_null() {
        props["datadog_site"] = json!(SITE);
    }
    let visibility = props[VISIBILITY].as_bool().unwrap_or(first_save);
    props[VISIBILITY] = json!(visibility);
    // CI visibility owns both switches. CE only synchronizes the log checkbox
    // on the first save. A later inconsistent edit must fail validation.
    events["pipeline_events"] = json!(visibility);
    events["job_events"] = json!(visibility);
    let archive = events[ARCHIVE].as_bool().unwrap_or(first_save) && (!first_save || visibility);
    events[ARCHIVE] = json!(archive);
    props[ARCHIVE] = json!(archive);
    // No implicit consent to send confidential note bodies.
    events["confidential_note_events"] = json!(false);
}

fn target(props: &Value) -> Result<Url> {
    let mut url = if let Some(api) = text(props, "api_url") {
        Url::parse(api)?
    } else {
        let domain = text(props, "datadog_site").context("missing Datadog site")?;
        let domain = domain.strip_prefix("app.").unwrap_or(domain);
        Url::parse(&format!("https://webhook-intake.{domain}/api/v2/webhook"))?
    };
    // CE replaces the entire query. Never persist an unused query credential
    // as part of the destination shown to integration administrators.
    url.set_query(None);
    Ok(url)
}

pub(super) async fn validate(app: &App, props: &mut Value) -> WriteResult<()> {
    static SITE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A[A-Za-z0-9_]+([-.][A-Za-z0-9_]+)*\.[A-Za-z]{2,5}(:[0-9]{1,5})?\z").unwrap()
    });
    static TAG_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\A[A-Za-z0-9_-]+:.*\S.*\z").unwrap());
    let mut errors = Vec::new();
    let mut invalid = |field: &str, reasons: &[&str]| errors.push(format!(":{field}=>{reasons:?}"));
    match text(props, "api_key") {
        None => invalid("api_key", &["can't be blank", "is invalid"]),
        Some(s) if !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') => {
            invalid("api_key", &["is invalid"])
        }
        _ => {}
    }
    let site = text(props, "datadog_site");
    let custom = text(props, "api_url").is_some();
    let valid_site = site.is_none_or(|s| SITE_RE.is_match(s));
    if !valid_site {
        invalid("datadog_site", &["is invalid"]);
    }
    if site.is_none() && !custom {
        invalid("datadog_site", &["can't be blank"]);
        invalid("api_url", &["can't be blank"]);
    } else if valid_site || custom {
        let field = if custom { "api_url" } else { "datadog_site" };
        match target(props) {
            Ok(url)
                if app
                    .webhook_remote
                    .webhook_url(text(props, "api_url").unwrap_or(url.as_str()))
                    .await
                    .is_ok() =>
            {
                if custom && props["api_url"].as_str().is_some_and(|s| s.contains('?')) {
                    props["api_url"] = json!(url.as_str());
                }
            }
            Ok(url) if matches!(url.scheme(), "http" | "https") => {
                invalid(field, &[blocked_host(Some(&url))]);
            }
            _ => invalid(field, &["is blocked: Only allowed schemes are http, https"]),
        }
    }
    if text(props, "datadog_tags").is_some_and(|s| {
        s.trim()
            .lines()
            .any(|line| !line.trim().is_empty() && !TAG_RE.is_match(line))
    }) {
        invalid("datadog_tags", &["have an invalid format"]);
    }
    if props[ARCHIVE] == true && props[VISIBILITY] != true {
        invalid(ARCHIVE, &["requires CI Visibility to be enabled"]);
    }
    validation_result(errors, false)
}

pub(super) fn endpoint(props: &Value) -> Result<Url> {
    let mut url = target(props)?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair(
            "dd-api-key",
            text(props, "api_key").context("missing Datadog key")?,
        );
        for (field, key) in [("datadog_env", "env"), ("datadog_service", "service")] {
            if let Some(value) = text(props, field) {
                query.append_pair(key, value);
            }
        }
        if let Some(tags) = text(props, "datadog_tags") {
            let tags = tags
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|tag| {
                    if tag.contains(',') {
                        format!("\"{tag}\"")
                    } else {
                        tag.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join(",");
            query.append_pair("tags", &tags);
        }
    }
    Ok(url)
}

pub(super) fn hook(event: &str, payload: &Value) -> Option<&'static str> {
    let kind = if event == "job" { "build" } else { event };
    if payload["object_kind"] != kind {
        return None;
    }
    match event {
        "pipeline" => Some("Pipeline Hook"),
        "job" => Some("Job Hook"),
        "archive_trace" => Some("Archive Trace Hook"),
        "push" => Some("Push Hook"),
        "merge_request" => Some("Merge Request Hook"),
        "note" => Some("Note Hook"),
        "tag_push" => Some("Tag Push Hook"),
        _ => None,
    }
}

pub(super) fn prepare(app: &App, event: &str, payload: &Value) -> Result<Value> {
    let mut body = payload.clone();
    let project = app.origin.join(
        body["project"]["path_with_namespace"]
            .as_str()
            .context("missing project path")?,
    )?;
    body["project"]["web_url"] = json!(project.as_str());
    if event == "archive_trace" {
        let id = body["project"]["id"]
            .as_i64()
            .context("missing project id")?;
        let job = body["build_id"].as_i64().context("missing job id")?;
        let url = app
            .origin
            .join(&format!("api/v4/projects/{id}/jobs/{job}/trace"))?;
        body["trace_url"] = json!(url.as_str());
    } else {
        webhooks::prepare_ci_payload(app, &mut body, event, &project)?;
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn datadog_destinations_replace_query_and_encode_tags() {
        let mut config = json!({"api_key":"fixture","datadog_site":"app.us5.datadoghq.com","datadog_service":"CI service","datadog_env":"qa+01","datadog_tags":"one:1\n\ntwo:2,3 "});
        let url = endpoint(&config).unwrap();
        assert_eq!(
            url.as_str(),
            "https://webhook-intake.us5.datadoghq.com/api/v2/webhook?dd-api-key=fixture&env=qa%2B01&service=CI+service&tags=one%3A1%2C%22two%3A2%2C3%22"
        );
        config["api_url"] = json!("https://fixture.invalid/path?unused=true");
        let custom = endpoint(&config).unwrap();
        assert_eq!(custom.query(), url.query());
        assert_eq!(custom.path(), "/path");
        for event in [
            "confidential_note",
            "issue",
            "confidential_issue",
            "deployment",
        ] {
            assert!(hook(event, &json!({"object_kind":event})).is_none());
        }
    }
}
