use super::{Binding, Gateway, ce_uri, pilot_response, post, send, submit, with_ce_headers};
use async_graphql_parser::{
    parse_query,
    types::{OperationType, Selection, SelectionSet},
};
use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::LazyLock, time::Duration};
use url::Url;

const MAX_HTML: usize = 2 * 1024 * 1024;
const META: &str = "query ResultPage($path: ID!, $iid: ID!) {
  project(fullPath: $path) { id pipeline(iid: $iid) { id totalJobs } }
}";
static QUERIES: LazyLock<[(&str, &str, Value); 4]> = LazyLock::new(|| {
    [
        (
            "getPipelineDetails",
            "projectPath",
            include_str!("../../graphql/pipeline_result/details.graphql"),
        ),
        (
            "getPipelineNeeds",
            "projectPath",
            include_str!("../../graphql/pipeline_result/needs.graphql"),
        ),
        (
            "getPipelinePermissions",
            "projectPath",
            include_str!("../../graphql/pipeline_result/permissions.graphql"),
        ),
        (
            "getPipelineHeaderData",
            "fullPath",
            concat!(
                include_str!("../../graphql/pipeline_result/header.graphql"),
                "\n",
                include_str!("../../graphql/pipeline_result/header_fragment.graphql")
            ),
        ),
    ]
    .map(|(name, path, query)| {
        (
            name,
            path,
            canonical_query(query).expect("valid pinned CE query"),
        )
    })
});

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    pub(super) ce_pipeline_id: i64,
    pub(super) ce_job_id: Option<i64>,
    #[serde(default)]
    pub(super) retry_jobs: bool,
    #[serde(default)]
    pub(super) cancel_jobs: bool,
}

pub(super) fn wants_html(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|types| {
            types.split(',').any(|item| {
                item.split(';')
                    .next()
                    .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/html"))
            })
        })
}

pub(super) fn is_ce_page_query(payload: &Value) -> bool {
    let Some(name @ ("getUser" | "getUserCallouts" | "getAsyncSuperSidebarData")) =
        payload["operationName"].as_str()
    else {
        return false;
    };
    let Some(doc) = payload["query"]
        .as_str()
        .and_then(|query| parse_query(query).ok())
    else {
        return false;
    };
    let mut operations = doc.operations.iter();
    operations.len() == 1
        && operations.next().is_some_and(|(op_name, op)| {
            op_name.is_some_and(|op_name| op_name == name) && op.node.ty == OperationType::Query
        })
}

pub(super) fn canonical_query(query: &str) -> Option<Value> {
    fn strip_typenames(set: &mut SelectionSet) {
        set.items.retain_mut(|selection| {
            match &mut selection.node {
                Selection::Field(field) => {
                    let field = &mut field.node;
                    if field.name.node == "__typename"
                        && field.alias.is_none()
                        && field.arguments.is_empty()
                        && field.directives.is_empty()
                        && field.selection_set.node.items.is_empty()
                    {
                        return false;
                    }
                    strip_typenames(&mut field.selection_set.node);
                }
                Selection::InlineFragment(fragment) => {
                    strip_typenames(&mut fragment.node.selection_set.node)
                }
                Selection::FragmentSpread(_) => {}
            }
            true
        });
    }
    fn strip_positions(value: &mut Value) {
        match value {
            Value::Object(map) => {
                if map.len() == 2 && map.contains_key("node") {
                    map.remove("pos");
                }
                map.values_mut().for_each(strip_positions);
            }
            Value::Array(items) => items.iter_mut().for_each(strip_positions),
            _ => {}
        }
    }
    use async_graphql_parser::types::DocumentOperations;
    let mut doc = parse_query(query).ok()?;
    let DocumentOperations::Multiple(operations) = &mut doc.operations else {
        return None;
    };
    if operations.len() != 1 {
        return None;
    }
    let operation = operations.values_mut().next()?;
    if operation.node.ty != OperationType::Query {
        return None;
    }
    strip_typenames(&mut operation.node.selection_set.node);
    for fragment in doc.fragments.values_mut() {
        strip_typenames(&mut fragment.node.selection_set.node);
    }
    let mut value = serde_json::to_value(doc).ok()?;
    strip_positions(&mut value);
    Some(value)
}

impl Binding {
    pub(super) fn result_path(&self, id: i64) -> String {
        format!("/{}/-/forge-pipelines/{id}", self.project)
    }

    pub(super) fn result_referer(
        &self,
        gateway: &Gateway,
        headers: &HeaderMap,
    ) -> Option<(i64, Option<i64>)> {
        let url = Url::parse(headers.get(header::REFERER)?.to_str().ok()?).ok()?;
        if url.origin() != gateway.public.origin() {
            return None;
        }
        // Guard both the graph view and the original client's history-mode tabs.
        let suffix = self.status_id(url.path())?;
        let (id, tail) = suffix.split_once('/').unwrap_or((suffix, ""));
        let job = tail.strip_prefix("jobs/").and_then(submit::positive_id);
        Some((submit::positive_id(id)?, job))
    }

    async fn forge_query(&self, gateway: &Gateway, body: &Value) -> Result<Value, StatusCode> {
        let mut request = post(self.forge.clone(), body);
        request
            .headers_mut()
            .insert("private-token", self.token.clone());
        send(gateway, request).await
    }

    fn result_pipeline<'a>(
        &self,
        data: &'a mut Value,
        id: i64,
    ) -> Result<&'a mut Value, StatusCode> {
        if data.get("errors").is_some()
            || data["data"]["project"]["id"]
                != format!("gid://gitlab/Project/{}", self.forge_project_id)
            || data["data"]["project"]["pipeline"]["id"]
                != format!("gid://gitlab/Ci::Pipeline/{id}")
        {
            return Err(StatusCode::FORBIDDEN);
        }
        data.pointer_mut("/data/project/pipeline")
            .ok_or(StatusCode::BAD_GATEWAY)
    }

    pub(super) async fn result_graphql(
        &self,
        gateway: &Gateway,
        headers: &HeaderMap,
        submit: &submit::Config,
        id: i64,
        payload: &Value,
    ) -> Result<Response, StatusCode> {
        let name = payload["operationName"]
            .as_str()
            .ok_or(StatusCode::FORBIDDEN)?;
        let (_, path, expected) = QUERIES
            .iter()
            .find(|(op, _, _)| *op == name)
            .ok_or(StatusCode::FORBIDDEN)?;
        let query = payload["query"].as_str().ok_or(StatusCode::BAD_REQUEST)?;
        if canonical_query(query).as_ref() != Some(expected)
            || payload["variables"][*path] != self.project
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        let authorized = self
            .status_data(gateway, headers, submit, id, false)
            .await?;
        let iid = authorized["iid"]
            .as_i64()
            .filter(|iid| *iid > 0)
            .ok_or(StatusCode::BAD_GATEWAY)?;
        let requested = &payload["variables"]["iid"];
        if requested.as_str() != Some(iid.to_string().as_str()) && requested.as_i64() != Some(iid) {
            return Err(StatusCode::FORBIDDEN);
        }
        let mut data = self
            .forge_query(
                gateway,
                &json!({"query":query,"operationName":name,
            "variables": {(*path): self.project, "iid": iid.to_string()}}),
            )
            .await?;
        let pipeline = self.result_pipeline(&mut data, id)?;
        restrict_actions(pipeline);
        if name == "getPipelineHeaderData" {
            pipeline["detailedStatus"]["detailsPath"] = self.result_path(id).into();
        } else if name == "getPipelineDetails"
            && let Some(config) = &self.result
            && config.ce_job_id.is_some()
        {
            super::job::link_graph_jobs(pipeline, &self.result_path(id), config.cancel_jobs);
        }
        Ok(pilot_response(data, "forge-pipeline-result-graphql"))
    }

    pub(super) async fn result_page(
        &self,
        gateway: &Gateway,
        headers: &HeaderMap,
        submit: &submit::Config,
        config: &Config,
        raw_id: &str,
    ) -> Result<Response, StatusCode> {
        let id = submit::positive_id(raw_id.trim_end_matches('/')).ok_or(StatusCode::NOT_FOUND)?;
        let data = self
            .status_data(gateway, headers, submit, id, false)
            .await?;
        let iid = data["iid"]
            .as_i64()
            .filter(|iid| *iid > 0)
            .ok_or(StatusCode::BAD_GATEWAY)?;
        let sha = data["sha"]
            .as_str()
            .filter(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or(StatusCode::BAD_GATEWAY)?;
        let mut meta = self
            .forge_query(
                gateway,
                &json!({"query":META,"variables":{"path":self.project,"iid":iid.to_string()}}),
            )
            .await?;
        let jobs = self.result_pipeline(&mut meta, id)?["totalJobs"]
            .as_u64()
            .ok_or(StatusCode::BAD_GATEWAY)?;
        let ce_id = config.ce_pipeline_id;
        let donor = format!("/{}/-/pipelines/{ce_id}", self.project);
        let (headers, html) = ce_html(gateway, headers, &donor).await?;
        let path = self.result_path(id);
        let html = rewrite_page(
            rebase_ce_page(html, &donor, &path, ce_id, id),
            &path,
            &format!("/{}/-/blob/{sha}", self.project),
            id,
            iid,
            jobs,
            ce_id,
        )?;
        Ok(html_response(&headers, html, "forge-pipeline-result"))
    }
}

pub(super) async fn ce_html(
    gateway: &Gateway,
    headers: &HeaderMap,
    path: &str,
) -> Result<(HeaderMap, String), StatusCode> {
    let request = Request::get(ce_uri(gateway, path)?)
        .header(header::ACCEPT, "text/html")
        .body(Body::empty())
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    tokio::time::timeout(Duration::from_secs(10), async {
        let response = gateway
            .client
            .request(with_ce_headers(request, headers))
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        if response.status() != StatusCode::OK
            || response.headers().contains_key(header::CONTENT_ENCODING)
            || !response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|kind| kind.to_str().ok())
                .is_some_and(|kind| kind.starts_with("text/html"))
        {
            return Err(StatusCode::BAD_GATEWAY);
        }
        let (parts, incoming) = response.into_parts();
        let bytes = to_bytes(Body::new(incoming), MAX_HTML)
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        let html = std::str::from_utf8(&bytes)
            .map_err(|_| StatusCode::BAD_GATEWAY)?
            .to_owned();
        Ok((parts.headers, html))
    })
    .await
    .map_err(|_| StatusCode::BAD_GATEWAY)?
}

pub(super) fn html_response(headers: &HeaderMap, html: String, route: &'static str) -> Response {
    let mut response = (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "same-origin"),
            (header::HeaderName::from_static("x-forge-web"), route),
        ],
        html,
    )
        .into_response();
    // Every Content-Security-Policy field contributes a separate policy.
    for key in [
        "content-security-policy",
        "content-security-policy-report-only",
        "x-frame-options",
        "x-content-type-options",
    ] {
        for value in headers.get_all(key) {
            response.headers_mut().append(key, value.clone());
        }
    }
    response
}

pub(super) fn rebase_ce_page(
    mut html: String,
    donor: &str,
    path: &str,
    ce_id: i64,
    id: i64,
) -> String {
    let escaped_path = html_escape(path);
    for quote in ["\"", "&quot;"] {
        html = html
            .replace(
                &format!("{donor}{quote}"),
                &format!("{escaped_path}{quote}"),
            )
            .replace(
                &format!("{quote}#{ce_id}{quote}"),
                &format!("{quote}#{id}{quote}"),
            );
    }
    html
}

fn restrict_actions(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            if let Some(permissions) = fields
                .get_mut("userPermissions")
                .and_then(Value::as_object_mut)
            {
                for permission in ["destroyPipeline", "updatePipeline", "cancelPipeline"] {
                    if let Some(value) = permissions.get_mut(permission) {
                        *value = false.into();
                    }
                }
            }
            for name in ["action", "detailsPath", "deploymentDetailsPath"] {
                if let Some(field) = fields.get_mut(name) {
                    *field = Value::Null;
                }
            }
            if let Some(field) = fields.get_mut("hasDetails") {
                *field = false.into();
            }
            fields.values_mut().for_each(restrict_actions);
        }
        Value::Array(items) => items.iter_mut().for_each(restrict_actions),
        _ => {}
    }
}

pub(super) fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn rewrite_page(
    mut html: String,
    path: &str,
    blob: &str,
    id: i64,
    iid: i64,
    jobs: u64,
    ce_id: i64,
) -> Result<String, StatusCode> {
    let iid = iid.to_string();
    let jobs = jobs.to_string();
    let etag = format!("/api/graphql:forge-pipelines/id/{id}");
    rewrite_tag(
        &mut html,
        "id=\"js-pipeline-header\"",
        &[
            ("data-pipeline-iid", &iid),
            ("data-graphql-resource-etag", &etag),
        ],
    )?;
    rewrite_tag(
        &mut html,
        "id=\"js-pipeline-tabs\"",
        &[
            ("data-pipeline-iid", &iid),
            ("data-graphql-resource-etag", &etag),
            ("data-pipeline-path", path),
            ("data-blob-path", blob),
            ("data-total-job-count", &jobs),
            ("data-failed-jobs-count", "0"),
            ("data-tests-count", "0"),
            ("data-has-test-report", "false"),
            ("data-can-read-variables", "false"),
            ("data-display-pipeline-variables", "false"),
            ("data-manual-variables-count", "0"),
            (
                "data-summary-endpoint",
                &format!("{path}/tests/summary.json"),
            ),
            ("data-suite-endpoint", &format!("{path}/tests/suite.json")),
        ],
    )?;
    reset_page_bootstrap(&mut html, path)?;
    Ok(html
        .replace(
            &format!("Pipeline #{ce_id} ·"),
            &format!("Pipeline #{id} ·"),
        )
        .replace(&format!(">#{ce_id}<"), &format!(">#{id}<")))
}

pub(super) fn reset_page_bootstrap(html: &mut String, path: &str) -> Result<(), StatusCode> {
    let startup = [
        ("gl.startup_graphql_calls = ", "[];"),
        ("gl.startup_calls = ", "{};"),
    ];
    if startup.iter().any(|(marker, _)| html.contains(marker)) {
        for (marker, replacement) in startup {
            let start = html.find(marker).ok_or(StatusCode::BAD_GATEWAY)? + marker.len();
            let end = html[start..].find('\n').ok_or(StatusCode::BAD_GATEWAY)? + start;
            if !html[start..end].trim_end().ends_with(';') {
                return Err(StatusCode::BAD_GATEWAY);
            }
            html.replace_range(start..end, replacement);
        }
    }
    rewrite_tag(
        html,
        "name=\"action-cable-url\"",
        &[("content", &format!("{path}/cable"))],
    )
}

pub(super) fn rewrite_tag(
    html: &mut String,
    marker: &str,
    attributes: &[(&str, &str)],
) -> Result<(), StatusCode> {
    let mut markers = html.match_indices(marker);
    let (index, _) = markers.next().ok_or(StatusCode::BAD_GATEWAY)?;
    if markers.next().is_some() {
        return Err(StatusCode::BAD_GATEWAY);
    }
    let start = html[..index].rfind('<').ok_or(StatusCode::BAD_GATEWAY)?;
    let end = index + html[index..].find('>').ok_or(StatusCode::BAD_GATEWAY)?;
    let mut tag = html[start..end].to_owned();
    for (key, value) in attributes {
        let pattern = format!(" {key}=\"");
        if let Some(start) = tag.find(&pattern).map(|pos| pos + pattern.len()) {
            let end = start + tag[start..].find('"').ok_or(StatusCode::BAD_GATEWAY)?;
            tag.replace_range(start..end, &html_escape(value));
        } else {
            tag.push_str(&format!("{pattern}{}\"", html_escape(value)));
        }
    }
    html.replace_range(start..end, &tag);
    Ok(())
}

#[cfg(test)]
#[test]
fn preserves_each_ce_security_policy_on_rewritten_html() {
    use axum::http::HeaderValue;

    let policies = [
        (
            "content-security-policy",
            ["default-src 'self'", "frame-ancestors 'none'"],
        ),
        (
            "content-security-policy-report-only",
            ["script-src 'self'", "connect-src 'self'"],
        ),
    ];
    let mut upstream = HeaderMap::new();
    for (key, values) in policies {
        for value in values {
            upstream.append(key, HeaderValue::from_static(value));
        }
    }
    upstream.insert(header::CACHE_CONTROL, HeaderValue::from_static("public"));
    upstream.insert(header::SET_COOKIE, HeaderValue::from_static("test=one"));

    let response = html_response(&upstream, "<p>Job</p>".into(), "forge-job-result");
    let headers = response.headers();
    for (key, values) in policies {
        let actual: Vec<_> = headers
            .get_all(key)
            .iter()
            .map(|value| value.to_str().unwrap())
            .collect();
        assert_eq!(actual, values);
    }
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers[header::REFERRER_POLICY], "same-origin");
    assert!(!headers.contains_key(header::SET_COOKIE));
}

#[cfg(test)]
#[test]
fn allowlist_compares_selection_and_ignores_apollo_typenames() {
    let original = "query Test($path: ID!) { project(fullPath: $path) { id } }";
    let apollo =
        "# formatting\nquery Test($path:ID!) { project(fullPath:$path) { id __typename } }";
    let different = "query Test($path: ID!) { project(fullPath: $path) { id secret } }";
    assert_eq!(canonical_query(original), canonical_query(apollo));
    assert_ne!(canonical_query(original), canonical_query(different));
    assert!(canonical_query("mutation Test { deletePipeline }").is_none());
}
