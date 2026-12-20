//! CE project integration editor backed by the integration API catalogue.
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

pub(super) fn find(param: &str) -> WebResult<(&'static str, &'static Spec)> {
    let slug = param.replace('_', "-");
    catalog::settings()
        .find(|(name, _)| *name == slug)
        .ok_or_else(missing)
}

// CE 19.6.2 project integration settings. The metadata is the pinned
// controller's public labels, sections, choice lists and trigger names.
// Requests and values are always restricted to GitCrab's API catalogue.
static METADATA: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../web/integrations/fields.json"))
        .expect("invalid CE integration metadata")
});

pub(super) fn description(slug: &str) -> &'static str {
    METADATA["descriptions"][slug].as_str().unwrap_or_default()
}

fn enabled(field: &str, state: &Value) -> bool {
    state["properties"][field]
        .as_bool()
        .or_else(|| state[field].as_bool())
        .unwrap_or(matches!(
            field,
            "enable_ssl_verification"
                | "google_play_protected_refs"
                | "app_store_protected_refs"
                | "datadog_ci_visibility"
                | "archive_trace_events"
        ))
}

fn field_data(slug: &str, spec: &Spec, state: &Value, name: &str) -> Value {
    let fields = &METADATA["fields"];
    let mut field = fields
        .get(format!("{slug}.{name}"))
        .unwrap_or(&fields[name])
        .clone();
    field["name"] = json!(name);
    field["required"] = json!(spec.required.iter().any(|key| key == name));
    let prop = &state["properties"][name];
    if name == "issues_enabled" || spec.booleans.iter().any(|key| key == name) {
        field["type"] = json!("checkbox");
        field["value"] = json!(enabled(name, state));
    } else if spec.masked(slug, name) {
        // The CE password field treats a non-empty value as a saved secret.
        // Never project an existing credential into data attributes.
        field["type"] = json!("password");
        field["value"] = if prop == true {
            json!(super::SECRET_MASK)
        } else {
            Value::Null
        };
    } else {
        if field["type"].is_null() {
            field["type"] = json!("text");
        }
        field["value"] = match prop {
            Value::Array(values) => json!(
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Value::Number(number) => json!(number.to_string()),
            _ => prop.clone(),
        };
    }
    field
}

pub(super) fn form(view: &View<'_>, root: &str, slug: &str, spec: &Spec, state: &Value) -> String {
    let mut result = mount(view, root, slug, spec, state, false);
    if state["parent"].is_object() {
        result.push_str(&mount(view, root, slug, spec, &state["parent"], true));
    }
    result
}

fn mount(
    view: &View<'_>,
    root: &str,
    slug: &str,
    spec: &Spec,
    state: &Value,
    default: bool,
) -> String {
    let index = root.rsplit_once('/').unwrap().0;
    let active = state["active"].as_bool().unwrap_or(true);
    let inherited = state["inherited"] == true;
    let parent = state["parent"]["id"].as_i64();
    let id = state["id"].as_i64();
    let mut events = vec![];
    let mut channels = Vec::new();
    let sections = METADATA["layouts"][slug]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|name| &METADATA["sections"][name])
        .collect::<Vec<_>>();
    let has_triggers = sections.is_empty() || sections.iter().any(|s| s["type"] == "trigger");
    if has_triggers {
        for name in &spec.booleans {
            let mut event = METADATA["events"][name].clone();
            if event.is_null() {
                continue;
            }
            event["name"] = json!(name);
            event["value"] = json!(enabled(name, state));
            if let Some(channel) = METADATA["channels"][name].as_str()
                && spec.text.iter().any(|k| k == channel)
                && !spec.masked(slug, channel)
            {
                channels.push(channel);
                event["field"] = json!({"name":channel,"value":state["properties"][channel]});
            }
            events.push(event);
        }
    }
    let fields = spec
        .required
        .iter()
        .chain(&spec.text)
        .chain(&spec.booleans)
        .filter(|field| {
            !channels.contains(&field.as_str())
                && !events.iter().any(|e| e["name"] == field.as_str())
        })
        .filter(|field| {
            slug != "datadog"
                || !matches!(
                    field.as_str(),
                    "build_events" | "subgroup_events" | "project_events" | "pipeline_events"
                )
        })
        .map(|field| field_data(slug, spec, state, field))
        .collect::<Vec<_>>();
    let description = match slug {
        "mattermost-slash-commands" => format!(
            "Request URL {}api/v4/projects/{}/integrations/mattermost_slash_commands/trigger",
            view.app.origin, view.project.api_id
        ),
        "zentao" => "ZenTao settings are managed by the group.".to_owned(),
        _ => description(slug).to_owned(),
    };
    let editable = slug != "zentao";
    format!(
        include_str!("../../../../web/integrations/form.html"),
        mount = if default {
            "js-vue-default-integration-settings"
        } else {
            "js-vue-integration-settings"
        },
        kind = slug.replace('-', "_"),
        index = index,
        path = root,
        project = view.project.api_id,
        id = id.map_or_else(String::new, |id| id.to_string()),
        inherited = parent
            .filter(|_| inherited && !default)
            .map_or_else(String::new, |id| id.to_string()),
        active = active || default,
        editable = editable,
        disabled = !editable,
        description = escape(&description),
        fields = escape(&json!(fields).to_string()),
        events = escape(&json!(events).to_string()),
        sections = escape(&json!(sections).to_string())
    )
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
    // Vue submits service[field]. Keep legacy integration[field] posts
    // valid for existing clients using the project settings endpoint.
    let mut fields: Fields = fields
        .into_iter()
        .map(|(key, value)| (key.replacen("service[", "integration[", 1), value))
        .collect();
    if let Some(parent) = fields.get("integration[inherit_from_id]") {
        fields.insert(
            "integration[use_inherited_settings]".into(),
            (!parent.is_empty()).to_string(),
        );
    }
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
