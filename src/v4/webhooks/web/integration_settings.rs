//! Project-level editor. No client-side JSON or raw model properties are
//! embedded. The project API's catalogue defines all accepted form fields.
use super::{
    App, Fields, Form, HeaderMap, Method, OriginalUri, Path, Response, State, StatusCode, View,
    WebError, WebResult, escape, json, missing, redirect, write_context,
};
use crate::v4::{
    input::WriteError,
    integrations::{
        self,
        catalog::{self, Spec},
    },
};
use serde_json::{Map, Value};
use std::fmt::Write as _;

pub(super) fn find(param: &str) -> WebResult<(&'static str, &'static Spec)> {
    let slug = param.replace('_', "-");
    catalog::settings()
        .find(|(name, _)| *name == slug)
        .ok_or_else(missing)
}

fn label(name: &str) -> String {
    let mut result = name
        .split('_')
        .map(|word| match word {
            "api" => "API",
            "url" => "URL",
            "id" => "ID",
            "ssl" => "SSL",
            "ci" => "CI",
            "irc" => "IRC",
            "jira" => "Jira",
            "datadog" => "Datadog",
            _ => word,
        })
        .collect::<Vec<_>>()
        .join(" ");
    result[..1].make_ascii_uppercase();
    result
}

fn choices(field: &str) -> &'static [(&'static str, &'static str)] {
    match field {
        "jira_auth_type" => &[
            ("0", "Basic"),
            ("1", "Personal access token"),
            ("2", "Service account"),
        ],
        "branches_to_be_notified" => &[
            ("all", "All branches"),
            ("default", "Default branch"),
            ("protected", "Protected branches"),
            ("default_and_protected", "Default and protected branches"),
        ],
        "labels_to_be_notified_behavior" => &[
            ("match_any", "Match any label"),
            ("match_all", "Match all labels"),
        ],
        _ => &[],
    }
}

fn checkbox(html: &mut String, key: &str, enabled: bool) {
    let checked = if enabled { " checked" } else { "" };
    write!(html,r#"<div class="gl-mb-3"><input type="hidden" name="integration[{key}]" value="0"><label><input id="integration_{key}" type="checkbox" name="integration[{key}]" value="1"{checked}> {}</label></div>"#,label(key)).unwrap();
}

pub(super) fn form(view: &View<'_>, root: &str, slug: &str, spec: &Spec, state: &Value) -> String {
    let index = root.rsplit_once('/').unwrap().0;
    let active = state["active"] == true;
    let inherited = state["inherited"] == true;
    let mut html = format!(r#"<p><a href="{index}">All integrations</a></p>"#);
    if slug == "zentao" {
        html.push_str("<p>ZenTao settings are managed by the group.</p>");
        if active {
            html.push_str("<p>Active · Inherited</p>");
        }
        return html;
    }
    let csrf = view.token_input();
    if inherited {
        html.push_str(
            "<p>Inherited from the group. Save changes to use custom project settings.</p>",
        );
    }
    if state["parent"] == true && (!inherited || !active) {
        write!(html,r#"<form method="post" action="{root}" class="gl-mb-5">{csrf}<button class="btn gl-button btn-default" name="integration[use_inherited_settings]" value="1">Use inherited settings</button></form>"#).unwrap();
    }
    write!(html,r#"<form method="post" action="{root}" autocomplete="off" class="gl-max-w-80">{csrf}<input type="hidden" name="_method" value="patch"><h2 class="gl-heading-3">Integration settings</h2>"#).unwrap();
    let props = &state["properties"];
    for field in spec.required.iter().chain(&spec.text) {
        let v = &props[field];
        if field == "issues_enabled" {
            checkbox(&mut html, field, v == true);
            continue;
        }
        let masked = spec.masked(slug, field);
        let saved = masked && v == true;
        let required = if spec.required.contains(field) && !saved {
            " required"
        } else {
            ""
        };
        let attrs = format!(
            r#"class="form-control gl-form-input" id="integration_{field}" name="integration[{field}]"{required}"#
        );
        write!(html,r#"<div class="form-group gl-mb-4"><label class="gl-font-bold" for="integration_{field}">{}</label>"#,label(field)).unwrap();
        let value = match v {
            _ if masked => String::new(),
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Array(values) => values
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", "),
            _ => String::new(),
        };
        let options = choices(field);
        if !options.is_empty() {
            write!(html, r#"<select {attrs}>"#).unwrap();
            for &(code, name) in options {
                let selected = if code == value { " selected" } else { "" };
                write!(html, r#"<option value="{code}"{selected}>{name}</option>"#).unwrap();
            }
            html.push_str("</select>");
        } else {
            let placeholder = if saved {
                "Stored · leave blank to keep"
            } else {
                ""
            };
            if matches!(
                field.as_str(),
                "service_account_key" | "app_store_private_key"
            ) {
                write!(html,r#"<textarea {attrs} spellcheck="false" rows="4" placeholder="{placeholder}"></textarea>"#).unwrap();
            } else {
                let kind = if masked { "password" } else { "text" };
                write!(html,r#"<input {attrs} type="{kind}" autocomplete="off" placeholder="{placeholder}" value="{}">"#,escape(&value)).unwrap();
            }
        }
        match field.as_str() {
            "issues_url"=>html.push_str("<small>Use <code>:id</code> for the issue identifier.</small>"),
            "project_keys"=>html.push_str("<small>Separate keys with commas.</small>"),
            "token" if slug=="mattermost-slash-commands"=>write!(html,"<p>Request URL <code>{}api/v4/projects/{}/integrations/mattermost_slash_commands/trigger</code></p>",escape(view.app.origin.as_str()),view.project.api_id).unwrap(),
            _=>{}
        }
        html.push_str("</div>");
    }
    for field in &spec.booleans {
        if slug == "datadog"
            && matches!(
                field.as_str(),
                "build_events" | "subgroup_events" | "project_events" | "pipeline_events"
            )
        {
            continue;
        }
        let default = matches!(
            field.as_str(),
            "enable_ssl_verification"
                | "google_play_protected_refs"
                | "app_store_protected_refs"
                | "datadog_ci_visibility"
                | "archive_trace_events"
        );
        let enabled = props[field]
            .as_bool()
            .or_else(|| state[field].as_bool())
            .unwrap_or(default);
        checkbox(&mut html, field, enabled);
    }
    write!(html,r#"<button type="submit" class="btn gl-button btn-confirm">Save changes</button> <a class="btn gl-button btn-default" href="{index}">Cancel</a></form>"#).unwrap();
    if active {
        write!(html,r#"<form action="{root}" method="post" class="gl-mt-5">{csrf}<input type="hidden" name="_method" value="delete"><button type="submit" class="btn gl-button btn-danger">Disable integration</button></form>"#).unwrap();
    }
    html
}

fn params(slug: &str, spec: &Spec, fields: &Fields) -> Map<String, Value> {
    let mut result = Map::new();
    let inherited = matches!(
        fields
            .get("integration[use_inherited_settings]")
            .map(String::as_str),
        Some("1" | "true")
    );
    result.insert("use_inherited_settings".to_owned(), json!(inherited));
    for field in spec.required.iter().chain(&spec.text).chain(&spec.booleans) {
        let Some(value) = fields.get(&format!("integration[{field}]")) else {
            continue;
        };
        if value.is_empty() && spec.masked(slug, field) {
            continue;
        }
        let parsed = match field.as_str() {
            "project_keys" => json!(
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            ),
            "issues_enabled" => json!(value == "1" || value == "true"),
            _ if value.is_empty() && spec.text.contains(field) => Value::Null,
            _ => json!(value),
        };
        result.insert(field.clone(), parsed);
    }
    result
}

pub(super) async fn change(
    State(app): State<App>,
    Path((owner, name, param)): Path<(String, String, String)>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
    Form(fields): Form<Vec<(String, String)>>,
) -> WebResult<Response> {
    let fields = fields.into_iter().collect();
    let project = write_context(&app, &headers, &format!("{owner}/{name}"), &fields).await?;
    let (slug, spec) = find(&param)?;
    let root = super::integration_logs::root(&app, &project, &param)?;
    let disable = method == Method::DELETE
        || fields.get("_method").is_some_and(|s| s == "delete")
        || fields
            .get("integration[active]")
            .is_some_and(|s| matches!(s.as_str(), "0" | "false"));
    let result = integrations::update_form(
        app.clone(),
        headers.clone(),
        project.api_id.to_string(),
        slug.to_owned(),
        params(slug, spec, &fields),
        disable,
    )
    .await;
    match result {
        Ok(()) => Ok(redirect(
            &format!("{root}/edit"),
            if disable { "disabled" } else { "saved" },
        )),
        Err(WriteError::Access(e)) if e.0 != StatusCode::BAD_REQUEST => Err(super::web_error(e)),
        Err(error) => {
            let reason = match error {
                WriteError::Validation(_, body) => body["error"]
                    .as_str()
                    .or_else(|| body["message"].as_str())
                    .unwrap_or("Invalid settings.")
                    .to_owned(),
                WriteError::Access(WebError(_, reason)) => reason.to_owned(),
            };
            let mut response = super::integration_logs::render_edit(
                &app,
                &headers,
                &uri,
                &format!("{owner}/{name}"),
                &param,
                &super::PageQuery::default(),
                Some(&reason),
            )
            .await?;
            *response.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
            Ok(response)
        }
    }
}
