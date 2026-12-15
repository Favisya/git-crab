use super::super::{Binding, Gateway, send, submit};
use axum::{
    body::to_bytes,
    extract::Request,
    http::{HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};

#[derive(Clone, Copy)]
pub(in crate::pipeline_inputs) enum JobAction {
    Retry,
    Cancel,
}

impl JobAction {
    pub(in crate::pipeline_inputs) fn target(suffix: &str) -> Option<(Self, i64, i64)> {
        let (pipeline, tail) = suffix.split_once("/jobs/")?;
        let (id, action) = tail.split_once('/')?;
        let action = match action {
            "retry" => Self::Retry,
            "cancel" => Self::Cancel,
            _ => return None,
        };
        Some((
            action,
            submit::positive_id(pipeline)?,
            submit::positive_id(id)?,
        ))
    }

    fn accepts_query(self, query: Option<&str>, path: &str) -> bool {
        match (self, query) {
            (Self::Retry, None) => true,
            (Self::Cancel, Some(query)) => {
                let mut params = url::form_urlencoded::parse(query.as_bytes());
                params
                    .next()
                    .is_some_and(|(name, value)| name == "continue[to]" && value == path)
                    && params.next().is_none()
            }
            _ => false,
        }
    }
}

pub(super) fn cancel_path(job: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("continue[to]", job)
        .finish();
    format!("{job}/cancel?{query}")
}

impl Binding {
    fn job_action_enabled(&self, action: JobAction) -> bool {
        self.result.as_ref().is_some_and(|result| match action {
            JobAction::Retry => result.retry_jobs,
            JobAction::Cancel => result.cancel_jobs,
        })
    }

    pub(in crate::pipeline_inputs) async fn mutate_job(
        &self,
        gateway: &Gateway,
        submit: &submit::Config,
        (action, pipeline, id): (JobAction, i64, i64),
        request: Request,
    ) -> Result<Response, StatusCode> {
        let path = format!("{}/jobs/{id}", self.result_path(pipeline));
        if !self.job_action_enabled(action)
            || self.result_referer(gateway, request.headers()) != Some((pipeline, Some(id)))
            || !action.accepts_query(request.uri().query(), &path)
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let (parts, body) = request.into_parts();
        let mut headers = parts.headers;
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .map(str::trim);
        if content_type != Some("application/x-www-form-urlencoded") {
            return Err(StatusCode::FORBIDDEN);
        }
        let bytes = to_bytes(body, 8192)
            .await
            .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
        let mut csrf = None;
        let mut method = false;
        for (name, value) in url::form_urlencoded::parse(&bytes) {
            match name.as_ref() {
                "authenticity_token" if csrf.is_none() && !value.is_empty() => {
                    csrf = Some(HeaderValue::from_str(&value).map_err(|_| StatusCode::FORBIDDEN)?);
                }
                "_method" if !method && value == "post" => method = true,
                _ => return Err(StatusCode::FORBIDDEN),
            }
        }
        let csrf = csrf.filter(|_| method).ok_or(StatusCode::FORBIDDEN)?;
        headers.insert("x-csrf-token", csrf);
        let original = self
            .result_job(gateway, &headers, submit, pipeline, id, true)
            .await?;
        let (operation, marker) = match (action, original.status) {
            (JobAction::Retry, "success" | "failed" | "canceled") => ("retry", "forge-job-retry"),
            (JobAction::Cancel, "pending") => ("cancel", "forge-job-cancel"),
            _ => return Err(StatusCode::FORBIDDEN),
        };
        // The CE binding covers ordinary branches. Forge applies its own ref policy when
        // taking the write lock, and the original pipeline keeps its pinned commit.
        self.ce_branch_sha(gateway, &headers, submit.branch())
            .await?;
        let mut write = self.forge_get_request(&format!(
            "/api/v4/projects/{}/jobs/{id}/{operation}",
            self.forge_project_id
        ))?;
        *write.method_mut() = Method::POST;
        let job = send(gateway, write).await?;
        let target = job["id"]
            .as_i64()
            .filter(|&target| match action {
                JobAction::Retry => target > 0 && target != id,
                JobAction::Cancel => target == id,
            })
            .ok_or(StatusCode::BAD_GATEWAY)?;
        if job["pipeline"]["id"] != pipeline
            || job["pipeline"]["project_id"] != self.forge_project_id
            || job["pipeline"]["sha"] != original.data["pipeline"]["sha"]
            || job["name"] != original.data["name"]
        {
            return Err(StatusCode::BAD_GATEWAY);
        }
        if matches!(action, JobAction::Cancel)
            && !matches!(job["status"].as_str(), Some("canceled" | "canceling"))
        {
            return Err(StatusCode::CONFLICT);
        }
        Ok((
            StatusCode::FOUND,
            [
                (
                    header::LOCATION,
                    format!("{}/jobs/{target}", original.pipeline_path),
                ),
                (header::CACHE_CONTROL, "no-store".to_owned()),
                (
                    header::HeaderName::from_static("x-forge-web"),
                    marker.to_owned(),
                ),
            ],
        )
            .into_response())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_continues_only_to_the_exact_bound_job() {
        let path = "/alice/repo/-/forge-pipelines/10/jobs/32";
        let endpoint = cancel_path(path);
        let (_, query) = endpoint.split_once('?').unwrap();
        assert!(JobAction::Cancel.accepts_query(Some(query), path));
        assert!(!JobAction::Cancel.accepts_query(Some(query), "/elsewhere"));
        assert!(!JobAction::Cancel.accepts_query(Some(&format!("{query}&force=true")), path));
        assert!(!JobAction::Cancel.accepts_query(None, path));
        assert!(!JobAction::Retry.accepts_query(Some(query), path));
    }
}
