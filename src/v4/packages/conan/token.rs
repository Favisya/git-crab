use super::{App, WebError, WebResult, auth, internal};
use crate::ci::secrets::Scope;
use axum::http::{HeaderMap, StatusCode, header};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{Months, Utc};
use uuid::Uuid;

fn unauthorized() -> WebError {
    WebError(StatusCode::UNAUTHORIZED, "Invalid Conan credential")
}

// Conan exchanges Basic credentials for a project-bound bearer. Keep the
// original credential sealed so every request rechecks revocation and scopes.
pub(super) struct Credentials {
    pub headers: HeaderMap,
    binding: Option<(Uuid, i64)>,
}

impl Credentials {
    pub fn parse(app: &App, id: &str, mut headers: HeaderMap) -> WebResult<Self> {
        if ["private-token", "deploy-token", "job-token"]
            .iter()
            .any(|k| headers.contains_key(*k))
            || headers.get_all(header::AUTHORIZATION).iter().count() > 1
        {
            return Err(unauthorized());
        }
        let mut binding = None;
        if let Some(value) = headers.get(header::AUTHORIZATION) {
            let (scheme, value) = value
                .to_str()
                .ok()
                .and_then(|v| v.split_once(' '))
                .ok_or_else(unauthorized)?;
            if scheme.eq_ignore_ascii_case("bearer") {
                let (uuid, data) = value.split_once('.').ok_or_else(unauthorized)?;
                let uuid = Uuid::parse_str(uuid).map_err(|_| unauthorized())?;
                let data = URL_SAFE_NO_PAD.decode(data).map_err(|_| unauthorized())?;
                let clear = app
                    .ci_key
                    .open(uuid, id, Scope::Conan, &data)
                    .map_err(|_| unauthorized())?;
                let (until, raw) = clear.split_once(':').ok_or_else(unauthorized)?;
                let until = until.parse().map_err(|_| unauthorized())?;
                if until <= Utc::now().timestamp() {
                    return Err(unauthorized());
                }
                let mut value = header::HeaderValue::from_str(raw).map_err(|_| unauthorized())?;
                value.set_sensitive(true);
                headers.insert(header::AUTHORIZATION, value);
                binding = Some((uuid, until));
            } else if !scheme.eq_ignore_ascii_case("basic") || value.is_empty() {
                return Err(unauthorized());
            }
        }
        Ok(Self { headers, binding })
    }

    pub fn check(&self, access: &auth::Grant) -> WebResult<()> {
        if self.binding.is_some_and(|(project, until)| {
            project != access.project.id || until <= Utc::now().timestamp()
        }) {
            return Err(unauthorized());
        }
        Ok(())
    }

    pub fn authenticated(&self) -> WebResult<&str> {
        self.headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(unauthorized)
    }

    pub fn issue(&self, app: &App, id: &str, access: &auth::Grant) -> WebResult<String> {
        if self.binding.is_some() {
            return Err(unauthorized());
        }
        // GitLab::ConanToken caps the session at three calendar months.
        // The live credential's earlier expiry and CI job deadline still apply.
        let until = (Utc::now() + Months::new(3)).timestamp();
        let clear = format!("{until}:{}", self.authenticated()?);
        let uuid = access.project.id;
        let sealed = app
            .ci_key
            .seal(uuid, id, Scope::Conan, &clear)
            .map_err(internal)?;
        Ok(format!("{uuid}.{}", URL_SAFE_NO_PAD.encode(sealed)))
    }
}
