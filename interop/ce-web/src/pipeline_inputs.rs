use super::{Gateway, validate_origin};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, time::Duration};
use url::{Host, Url};

mod job;
mod needs;
mod result;
mod submit;

const LIMIT: usize = 128 * 1024;
const OPERATION: &str = "ciPipelineCreationInputs";
// GitLab CE checks CSRF only for cookie-authenticated GraphQL mutations. The
// first operation selects only the mutation type name and does not write data.
const CE_CHECK: &str = "mutation { __typename }";
const CE_IDENTITY: &str = "query PipelineInputsSession($path: ID!) { currentUser { id username } project(fullPath: $path) { id fullPath userPermissions { createPipeline } } }";
const FORGE_QUERY: &str = "query ciPipelineCreationInputs($fullPath: ID!, $ref: String!, $failOnCacheMiss: Boolean = false) {
  currentUser { username }
  project(fullPath: $fullPath) {
    id fullPath __typename
    ciPipelineCreationInputs(ref: $ref, failOnCacheMiss: $failOnCacheMiss) {
      default description name options regex required type __typename
      rules {
        default options __typename
        conditionTree {
          operator field value __typename
          children { operator field value __typename children { operator field value __typename } }
        }
      }
    }
  }
}";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    forge_origin: String,
    project_path: String,
    username: String,
    ce_user_id: u64,
    ce_project_id: u64,
    forge_project_id: i64,
    forge_token: String,
    submit: Option<submit::Config>,
    needs: Option<needs::Config>,
    result: Option<result::Config>,
}

pub(super) struct Binding {
    forge: Uri,
    token: HeaderValue,
    project: String,
    username: String,
    ce_user: String,
    ce_project: String,
    forge_project_id: i64,
    submit: Option<submit::Config>,
    needs: Option<needs::Config>,
    result: Option<result::Config>,
}

pub(super) enum Route {
    Forward(Request),
    Respond(Response),
}

pub(super) fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    }
}

impl Binding {
    pub(super) fn load(path: &Path) -> Result<Self> {
        let file = fs::File::open(path).context("open pipeline input binding")?;
        let metadata = file.metadata()?;
        ensure!(
            metadata.is_file()
                && metadata.len() <= 8192
                && metadata.permissions().mode() & 0o077 == 0,
            "the pipeline input binding must be a private regular file under 8 KiB"
        );
        let config: Config =
            serde_json::from_reader(file).context("invalid pipeline input binding")?;
        if let Some(submit) = &config.submit {
            ensure!(
                submit.forge_user_id > 0
                    && valid_ref(submit.branch())
                    && !submit.branch().starts_with("refs/"),
                "invalid pipeline submit binding"
            );
        }
        if let Some(needs) = &config.needs {
            ensure!(needs.valid(), "invalid pipeline graph binding");
        }
        if let Some(result) = &config.result {
            ensure!(
                config.submit.is_some()
                    && result.ce_pipeline_id > 0
                    && result.ce_job_id.is_none_or(|id| id > 0)
                    && (!(result.retry_jobs || result.cancel_jobs) || result.ce_job_id.is_some()),
                "invalid pipeline result binding"
            );
        }
        let forge = Url::parse(&config.forge_origin).context("invalid Forge origin")?;
        validate_origin(&forge)?;
        ensure!(
            forge.scheme() == "http" && is_loopback(&forge),
            "the pipeline input binding requires a loopback Forge HTTP origin"
        );
        ensure!(
            config.ce_user_id > 0
                && config.ce_project_id > 0
                && config.forge_project_id > 0
                && !config.username.is_empty()
                && config.project_path.contains('/')
                && !config.forge_token.is_empty()
                && config.forge_token.len() <= 512,
            "missing pipeline input binding identity or project"
        );
        let mut token =
            HeaderValue::from_str(&config.forge_token).context("invalid Forge token header")?;
        token.set_sensitive(true);
        Ok(Self {
            forge: forge.join("/api/graphql")?.as_str().parse()?,
            token,
            project: config.project_path,
            username: config.username,
            ce_user: format!("gid://gitlab/User/{}", config.ce_user_id),
            ce_project: format!("gid://gitlab/Project/{}", config.ce_project_id),
            forge_project_id: config.forge_project_id,
            submit: config.submit,
            needs: config.needs,
            result: config.result,
        })
    }

    pub(super) async fn route(&self, gateway: &Gateway, request: Request) -> Route {
        if let Some(submit) = &self.submit
            && request.method() == Method::POST
            && let Some(target) = self
                .status_id(request.uri().path())
                .and_then(job::JobAction::target)
        {
            return Route::Respond(
                self.mutate_job(gateway, submit, target, request)
                    .await
                    .unwrap_or_else(failure),
            );
        }
        if let Some(submit) = &self.submit
            && request.method() == Method::GET
            && let Some(id) = self.status_id(request.uri().path())
        {
            if let Some((pipeline, tail)) = id.split_once("/jobs/") {
                return Route::Respond(
                    self.job_result(gateway, request.headers(), submit, pipeline, tail)
                        .await
                        .unwrap_or_else(failure),
                );
            }
            if let Some(result) = &self.result
                && result::wants_html(request.headers())
            {
                return Route::Respond(
                    self.result_page(gateway, request.headers(), submit, result, id)
                        .await
                        .unwrap_or_else(failure),
                );
            }
            return Route::Respond(
                self.status(gateway, request.headers(), submit, id)
                    .await
                    .unwrap_or_else(failure),
            );
        }
        let from_result = self
            .result
            .as_ref()
            .and_then(|_| self.result_referer(gateway, request.headers()));
        if from_result.is_some()
            && !matches!(*request.method(), Method::GET | Method::HEAD)
            && (request.method() != Method::POST || request.uri().path() != "/api/graphql")
        {
            return Route::Respond(failure(StatusCode::FORBIDDEN));
        }
        if request.method() != Method::POST
            || request.uri().path() != "/api/graphql"
            || request
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|value| value.to_str().ok()?.parse::<usize>().ok())
                .is_some_and(|length| length > LIMIT)
            || !request
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|content| {
                    content
                        .split(';')
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .eq_ignore_ascii_case("application/json")
                })
        {
            if from_result.is_some() && request.uri().path() == "/api/graphql" {
                return Route::Respond(failure(StatusCode::BAD_REQUEST));
            }
            return Route::Forward(request);
        }
        let (parts, body) = request.into_parts();
        let Ok(bytes) = to_bytes(body, LIMIT).await else {
            return Route::Respond(failure(StatusCode::PAYLOAD_TOO_LARGE));
        };
        let payload: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        if let (Some((pipeline, job)), Some(submit)) = (from_result, &self.submit) {
            if result::is_ce_page_query(&payload) {
                return Route::Forward(Request::from_parts(parts, Body::from(bytes)));
            }
            let outcome = if let Some(job) = job {
                self.job_graphql(gateway, &parts.headers, submit, (pipeline, job), &payload)
                    .await
            } else {
                self.result_graphql(gateway, &parts.headers, submit, pipeline, &payload)
                    .await
            };
            return Route::Respond(outcome.unwrap_or_else(failure));
        }
        let variables = &payload["variables"];
        if payload["operationName"] == OPERATION && variables["fullPath"] == self.project {
            return Route::Respond(
                self.preview(gateway, &parts.headers, variables)
                    .await
                    .unwrap_or_else(failure),
            );
        }
        if let Some(submit) = &self.submit
            && payload["operationName"] == submit::OPERATION
            && variables["input"]["projectPath"] == self.project
        {
            return Route::Respond(
                self.launch(gateway, &parts.headers, submit, &variables["input"])
                    .await
                    .unwrap_or_else(failure),
            );
        }
        if let Some(needs) = &self.needs
            && payload["operationName"] == needs::OPERATION
            && variables["projectPath"] == self.project
            && needs.matches_iid(&variables["iid"])
        {
            return Route::Respond(
                self.graph_needs(gateway, &parts.headers, needs)
                    .await
                    .unwrap_or_else(failure),
            );
        }
        Route::Forward(Request::from_parts(parts, Body::from(bytes)))
    }

    async fn preview(
        &self,
        gateway: &Gateway,
        headers: &HeaderMap,
        variables: &Value,
    ) -> Result<Response, StatusCode> {
        let reference = variables["ref"]
            .as_str()
            .filter(|reference| valid_ref(reference))
            .ok_or(StatusCode::BAD_REQUEST)?;
        let fail_on_cache_miss = match variables.get("failOnCacheMiss") {
            Some(Value::Bool(value)) => *value,
            None | Some(Value::Null) => false,
            _ => return Err(StatusCode::BAD_REQUEST),
        };
        self.authorize_ce(gateway, headers, true).await?;
        let mut request = post(
            self.forge.clone(),
            &json!({
                "query": FORGE_QUERY, "operationName": OPERATION,
                "variables": {"fullPath": self.project, "ref": reference, "failOnCacheMiss": fail_on_cache_miss},
            }),
        );
        request
            .headers_mut()
            .insert("private-token", self.token.clone());
        let mut response = send(gateway, request).await?;
        let data = response
            .get_mut("data")
            .and_then(Value::as_object_mut)
            .ok_or(StatusCode::FORBIDDEN)?;
        if !data
            .remove("currentUser")
            .is_some_and(|user| user["username"] == self.username)
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let project = data
            .get_mut("project")
            .and_then(Value::as_object_mut)
            .ok_or(StatusCode::FORBIDDEN)?;
        let expected = format!("gid://gitlab/Project/{}", self.forge_project_id);
        if project.get("id").and_then(Value::as_str) != Some(expected.as_str())
            || !project
                .remove("fullPath")
                .is_some_and(|path| path == self.project)
            || !project
                .get("ciPipelineCreationInputs")
                .is_some_and(Value::is_array)
        {
            return Err(StatusCode::FORBIDDEN);
        }
        project.insert("id".into(), self.ce_project.clone().into());
        Ok(pilot_response(response, "forge-pipeline-inputs"))
    }

    async fn authorize_ce(
        &self,
        gateway: &Gateway,
        headers: &HeaderMap,
        csrf: bool,
    ) -> Result<(), StatusCode> {
        if !headers.contains_key(header::COOKIE)
            || csrf
                && (headers
                    .get(header::ORIGIN)
                    .and_then(|value| value.to_str().ok())
                    != Some(gateway.public.origin().ascii_serialization().as_str())
                    || !headers.contains_key("x-csrf-token"))
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let identity_query = json!({"query": CE_IDENTITY, "variables": {"path": self.project}});
        let proof = if csrf {
            json!([{"query": CE_CHECK}, identity_query])
        } else {
            identity_query
        };
        let request = with_ce_headers(post(ce_uri(gateway, "/api/graphql")?, &proof), headers);
        let proof = send(gateway, request).await?;
        let identity = if csrf {
            if proof[0] != json!({"data": {"__typename": "Mutation"}}) {
                return Err(StatusCode::FORBIDDEN);
            }
            &proof[1]
        } else {
            &proof
        };
        let principal = &identity["data"]["currentUser"];
        let permissions = &identity["data"]["project"];
        if identity.get("errors").is_some()
            || principal["id"] != self.ce_user
            || principal["username"] != self.username
            || permissions["id"] != self.ce_project
            || permissions["fullPath"] != self.project
            || permissions["userPermissions"]["createPipeline"] != true
        {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(())
    }
}

fn valid_ref(reference: &str) -> bool {
    !reference.is_empty() && reference.len() <= 1024 && !reference.chars().any(char::is_control)
}

fn ce_uri(gateway: &Gateway, path: &str) -> Result<Uri, StatusCode> {
    Uri::builder()
        .scheme("http")
        .authority(gateway.upstream.clone())
        .path_and_query(path)
        .build()
        .map_err(|_| StatusCode::BAD_GATEWAY)
}

fn with_ce_headers(mut request: Request, headers: &HeaderMap) -> Request {
    for name in [
        "cookie",
        "origin",
        "x-csrf-token",
        "host",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-forwarded-port",
        "x-forwarded-proto",
    ] {
        if let Some(value) = headers.get(name) {
            request.headers_mut().insert(name, value.clone());
        }
    }
    request
}

fn pilot_response(response: Value, route: &'static str) -> Response {
    (
        [(header::CACHE_CONTROL, "no-store")],
        [("x-forge-web", route)],
        Json(response),
    )
        .into_response()
}

fn post(uri: Uri, payload: &Value) -> Request {
    Request::post(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(payload.to_string()))
        .expect("valid JSON request")
}

async fn send(gateway: &Gateway, request: Request) -> Result<Value, StatusCode> {
    tokio::time::timeout(Duration::from_secs(10), async {
        let response = gateway
            .client
            .request(request)
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        if !response.status().is_success() {
            return Err(if response.status().is_client_error() {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::BAD_GATEWAY
            });
        }
        let bytes = to_bytes(Body::new(response.into_body()), LIMIT)
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_GATEWAY)
    })
    .await
    .map_err(|_| StatusCode::BAD_GATEWAY)?
}

fn failure(status: StatusCode) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"errors":[{"message":"Pipeline operation unavailable"}]})),
    )
        .into_response()
}
