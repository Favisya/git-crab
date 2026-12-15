use super::{Binding, Gateway, ce_uri, pilot_response, post, send, with_ce_headers};
use axum::{
    body::Body,
    extract::Request,
    http::{HeaderMap, StatusCode, Uri},
    response::Response,
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

pub(super) const OPERATION: &str = "internalPipelineCreate";
const MUTATION: &str = "mutation internalPipelineCreate($input: PipelineCreateInput!) {
  pipelineCreate(input: $input) {
    clientMutationId errors __typename
    pipeline {
      id path __typename
      errorMessages { nodes { id content __typename } __typename }
      warningMessages { nodes { id content __typename } __typename }
    }
  }
}";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    pub(super) forge_user_id: i64,
    #[serde(rename = "ref")]
    pub(super) reference: String,
}

impl Config {
    pub(super) fn branch(&self) -> &str {
        self.reference
            .strip_prefix("refs/heads/")
            .unwrap_or(&self.reference)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Arguments {
    project_path: String,
    #[serde(rename = "ref")]
    reference: String,
    variables: Option<Vec<Value>>,
    inputs: Option<Vec<Input>>,
    client_mutation_id: Option<String>,
    #[serde(rename = "async")]
    asynchronous: Option<bool>,
    merge_request_iid: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Input {
    name: String,
    value: Value,
}

fn valid_value(value: &Value, depth: usize) -> bool {
    match value {
        Value::String(_) | Value::Bool(_) | Value::Number(_) => true,
        Value::Array(items) if depth < 4 && items.len() <= 128 => {
            items.iter().all(|item| valid_value(item, depth + 1))
        }
        _ => false,
    }
}

impl Arguments {
    fn valid(&self, binding: &Binding, config: &Config) -> bool {
        let mut names = HashSet::new();
        self.project_path == binding.project
            && (self.reference == config.branch()
                || self.reference.strip_prefix("refs/heads/") == Some(config.branch()))
            && self.variables.as_ref().is_none_or(Vec::is_empty)
            && !self.asynchronous.unwrap_or(false)
            && self.merge_request_iid.is_none()
            && self
                .client_mutation_id
                .as_ref()
                .is_none_or(|id| id.len() <= 128)
            && self.inputs.as_ref().is_none_or(|inputs| {
                inputs.len() <= 128
                    && inputs.iter().all(|input| {
                        !input.name.is_empty()
                            && input.name.len() <= 128
                            && input.name.bytes().all(|byte| {
                                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
                            })
                            && names.insert(&input.name)
                            && valid_value(&input.value, 0)
                    })
            })
    }
}

impl Binding {
    pub(super) fn status_id<'a>(&self, path: &'a str) -> Option<&'a str> {
        path.strip_prefix('/')?
            .strip_prefix(&self.project)?
            .strip_prefix("/-/forge-pipelines/")
    }

    pub(super) async fn launch(
        &self,
        gateway: &Gateway,
        headers: &HeaderMap,
        config: &Config,
        input: &Value,
    ) -> Result<Response, StatusCode> {
        let arguments: Arguments =
            serde_json::from_value(input.clone()).map_err(|_| StatusCode::BAD_REQUEST)?;
        if !arguments.valid(self, config) {
            return Err(StatusCode::BAD_REQUEST);
        }
        self.authorize_ce(gateway, headers, true).await?;
        let sha = self
            .ce_branch_sha(gateway, headers, config.branch())
            .await?;
        let project_id = self.forge_project_id.to_string();
        let mut request = post(
            self.forge.clone(),
            &json!({
                "query": MUTATION,
                "operationName": OPERATION,
                "variables": {"input": {
                    "projectPath": project_id,
                    "ref": format!("refs/heads/{}", config.branch()),
                    "inputs": arguments.inputs,
                    "clientMutationId": arguments.client_mutation_id,
                    "forgeBinding": {
                        "username": self.username,
                        "userId": config.forge_user_id.to_string(),
                        "projectId": project_id,
                        "projectPath": self.project,
                        "refSha": sha,
                    },
                }},
            }),
        );
        request
            .headers_mut()
            .insert("private-token", self.token.clone());
        let mut response = send(gateway, request).await?;
        if response.get("errors").is_some() {
            return Err(StatusCode::FORBIDDEN);
        }
        let payload = response
            .pointer_mut("/data/pipelineCreate")
            .and_then(Value::as_object_mut)
            .ok_or(StatusCode::BAD_GATEWAY)?;
        let errors = payload["errors"]
            .as_array()
            .ok_or(StatusCode::BAD_GATEWAY)?;
        let failed = !errors.is_empty();
        match payload.get_mut("pipeline") {
            Some(Value::Null) if failed => {}
            Some(Value::Object(pipeline)) if !failed => {
                let id = pipeline
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| id.strip_prefix("gid://gitlab/Ci::Pipeline/"))
                    .and_then(positive_id)
                    .ok_or(StatusCode::BAD_GATEWAY)?;
                pipeline.insert(
                    "path".into(),
                    format!("/{}/-/forge-pipelines/{id}", self.project).into(),
                );
            }
            _ => return Err(StatusCode::BAD_GATEWAY),
        }
        Ok(pilot_response(response, "forge-pipeline-submit"))
    }

    pub(super) async fn status(
        &self,
        gateway: &Gateway,
        headers: &HeaderMap,
        config: &Config,
        pipeline: &str,
    ) -> Result<Response, StatusCode> {
        let id = positive_id(pipeline).ok_or(StatusCode::NOT_FOUND)?;
        let mut data = self
            .status_data(gateway, headers, config, id, false)
            .await?;
        data.as_object_mut()
            .ok_or(StatusCode::BAD_GATEWAY)?
            .remove("web_url");
        Ok(pilot_response(data, "forge-pipeline-status"))
    }

    pub(super) async fn status_data(
        &self,
        gateway: &Gateway,
        headers: &HeaderMap,
        config: &Config,
        id: i64,
        csrf: bool,
    ) -> Result<Value, StatusCode> {
        self.authorize_ce(gateway, headers, csrf).await?;
        let actor = self.forge_get(gateway, "/api/v4/user").await?;
        if actor["id"] != config.forge_user_id || actor["username"] != self.username {
            return Err(StatusCode::FORBIDDEN);
        }
        let data = self
            .forge_get(
                gateway,
                &format!("/api/v4/projects/{}/pipelines/{id}", self.forge_project_id),
            )
            .await?;
        if data["project_id"] != self.forge_project_id
            || data["id"] != id
            || data["source"] != "web"
            || data["user"]["username"] != self.username
            || data["user"]["id"] != config.forge_user_id
            || data["ref"] != config.branch()
            || data["tag"] != false
        {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(data)
    }

    pub(super) async fn ce_branch_sha(
        &self,
        gateway: &Gateway,
        headers: &HeaderMap,
        branch: &str,
    ) -> Result<String, StatusCode> {
        let project_id = self
            .ce_project
            .strip_prefix("gid://gitlab/Project/")
            .ok_or(StatusCode::BAD_GATEWAY)?;
        let encoded = utf8_percent_encode(branch, NON_ALPHANUMERIC);
        let uri = ce_uri(
            gateway,
            &format!("/api/v4/projects/{project_id}/repository/branches/{encoded}"),
        )?;
        let request = Request::get(uri)
            .body(Body::empty())
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        let metadata = send(gateway, with_ce_headers(request, headers)).await?;
        if metadata["name"] != branch || metadata["protected"] != false {
            return Err(StatusCode::FORBIDDEN);
        }
        metadata["commit"]["id"]
            .as_str()
            .filter(|sha| sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .map(str::to_owned)
            .ok_or(StatusCode::BAD_GATEWAY)
    }

    pub(super) async fn forge_get(
        &self,
        gateway: &Gateway,
        path: &str,
    ) -> Result<Value, StatusCode> {
        send(gateway, self.forge_get_request(path)?).await
    }

    pub(super) fn forge_get_request(&self, path: &str) -> Result<Request, StatusCode> {
        let uri = Uri::builder()
            .scheme("http")
            .authority(
                self.forge
                    .authority()
                    .cloned()
                    .ok_or(StatusCode::BAD_GATEWAY)?,
            )
            .path_and_query(path)
            .build()
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        Request::get(uri)
            .header("private-token", self.token.clone())
            .body(Body::empty())
            .map_err(|_| StatusCode::BAD_GATEWAY)
    }
}

pub(super) fn positive_id(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<i64>().ok().filter(|id| *id > 0)
}
