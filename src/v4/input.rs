use axum::{
    Form, Json,
    extract::{FromRequest, RawForm, Request},
    http::header,
    response::{IntoResponse, Response},
};
use serde::de::DeserializeOwned;

/// GitLab v4 accepts a URL-encoded form or JSON for these write endpoints.
pub(crate) struct Input<T>(pub T);

// CE also accepts clients that explicitly serialize the absent DELETE
// payload as JSON null. Keep malformed JSON and other media types distinct.
pub(super) fn empty_delete_body(headers: &axum::http::HeaderMap, body: &[u8]) -> bool {
    body.is_empty()
        || (body.trim_ascii() == b"null"
            && headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(';').next())
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json")))
}

pub(super) type WriteResult<T> = Result<T, WriteError>;

// Keep the field-specific API validation envelope separate from access errors.
pub(super) enum WriteError {
    Access(crate::access::WebError),
    Validation(axum::http::StatusCode, Json<serde_json::Value>),
}

impl From<crate::access::WebError> for WriteError {
    fn from(error: crate::access::WebError) -> Self {
        Self::Access(error)
    }
}

impl From<(axum::http::StatusCode, Json<serde_json::Value>)> for WriteError {
    fn from((status, body): (axum::http::StatusCode, Json<serde_json::Value>)) -> Self {
        Self::Validation(status, body)
    }
}

impl IntoResponse for WriteError {
    fn into_response(self) -> Response {
        match self {
            Self::Access(error) => error.into_response(),
            Self::Validation(status, body) => (status, body).into_response(),
        }
    }
}

impl<S, T> FromRequest<S> for Input<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Send,
{
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let form = is_form(&request);
        if form {
            Form::<T>::from_request(request, state)
                .await
                .map(|Form(data)| Self(data))
                .map_err(IntoResponse::into_response)
        } else {
            Json::<T>::from_request(request, state)
                .await
                .map(|Json(data)| Self(data))
                .map_err(IntoResponse::into_response)
        }
    }
}

pub(super) fn is_form(request: &Request) -> bool {
    request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media| {
            media
                .trim()
                .eq_ignore_ascii_case("application/x-www-form-urlencoded")
        })
}

/// Rack encodes arrays of hashes as actions[][field]. A repeated field starts the
/// next element. Explicit indices and ordinary scalar fields pass through unchanged.
pub(super) fn indexed_form(raw: &[u8], empty_array: Option<&str>) -> String {
    use std::collections::{HashMap, HashSet};
    let mut groups: HashMap<String, (usize, HashSet<String>)> = HashMap::new();
    let mut out = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in url::form_urlencoded::parse(raw) {
        if empty_array == Some(key.as_ref()) && value.is_empty() {
            continue;
        }
        match key.split_once("[][") {
            Some((name, field)) if !name.contains('[') && field.ends_with(']') => {
                let (index, keys) = groups.entry(name.to_owned()).or_default();
                if keys.contains(field) {
                    *index += 1;
                    keys.clear();
                }
                keys.insert(field.to_owned());
                out.append_pair(&format!("{name}[{index}][{field}"), &value);
            }
            _ => {
                out.append_pair(&key, &value);
            }
        }
    }
    out.finish()
}

pub(in crate::v4) struct NestedInput<T>(pub T);

impl<S, T> FromRequest<S> for NestedInput<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Send,
{
    type Rejection = Response;
    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        if is_form(&request) {
            let RawForm(raw) = RawForm::from_request(request, state)
                .await
                .map_err(IntoResponse::into_response)?;
            serde_qs::Config::new()
                .use_form_encoding(true)
                .max_depth(5)
                .deserialize_str(&indexed_form(&raw, None))
                .map(Self)
                .map_err(|_| super::bad_request("Invalid form parameters").into_response())
        } else {
            Json::<T>::from_request(request, state)
                .await
                .map(|Json(data)| Self(data))
                .map_err(IntoResponse::into_response)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Form {
        tag_list: Vec<String>,
        actions: Vec<Action>,
    }
    #[derive(Deserialize)]
    struct Action {
        file_path: String,
        content: String,
    }

    #[test]
    fn keeps_action_boundaries_and_repeated_tags_in_rack_forms() {
        let raw = b"tag_list%5B%5D=one&tag_list%5B%5D=two&actions%5B%5D%5Bfile_path%5D=a&actions%5B%5D%5Bcontent%5D=first%2Bline&actions%5B%5D%5Bfile_path%5D=b&actions%5B%5D%5Bcontent%5D=second";
        let input: Form = serde_qs::Config::new()
            .use_form_encoding(true)
            .deserialize_str(&indexed_form(raw, None))
            .unwrap();
        assert_eq!(input.tag_list, ["one", "two"]);
        assert_eq!(input.actions.len(), 2);
        assert_eq!(input.actions[0].content, "first+line");
        assert_eq!(input.actions[1].file_path, "b");
    }
}
