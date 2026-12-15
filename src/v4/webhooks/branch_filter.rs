use crate::{
    access::{WebError, WebResult, internal},
    ci::inputs::compile_untrusted_regexp,
    projects::git,
    protection::compile_patterns,
};
use axum::http::StatusCode;

const INVALID_FILTER: WebError = WebError(
    StatusCode::UNPROCESSABLE_ENTITY,
    "Invalid branch filter given",
);

pub(super) async fn validate(strategy: &str, pattern: Option<&str>) -> WebResult<Option<String>> {
    let pattern = pattern.filter(|pattern| !pattern.trim().is_empty());
    match (strategy, pattern) {
        ("all_branches", _) | ("wildcard" | "regex", None) => Ok(None),
        ("wildcard", Some(pattern)) => {
            let pattern = pattern.trim();
            let branch = pattern.replace('*', "x");
            if pattern.len() > 4000
                || branch == "HEAD"
                || branch.starts_with('-')
                || branch.starts_with("refs/heads/")
                || branch.starts_with("refs/remotes/")
                || branch.contains('\0')
                || !git()
                    .args(["check-ref-format", &format!("refs/heads/{branch}")])
                    .output()
                    .await
                    .map_err(internal)?
                    .status
                    .success()
            {
                return Err(INVALID_FILTER);
            }
            Ok(Some(pattern.to_owned()))
        }
        ("regex", Some(pattern)) => {
            compile_untrusted_regexp(pattern).ok_or(INVALID_FILTER)?;
            Ok(Some(pattern.to_owned()))
        }
        _ => Err(WebError(
            StatusCode::BAD_REQUEST,
            "Invalid branch filter strategy",
        )),
    }
}

pub(super) fn matches(strategy: &str, pattern: Option<&String>, reference: &str) -> bool {
    let Some(pattern) = pattern else { return true };
    let branch = reference.strip_prefix("refs/heads/").unwrap_or(reference);
    match strategy {
        "all_branches" => true,
        "wildcard" => compile_patterns([pattern]).is_ok_and(|set| set.is_match(branch.as_bytes())),
        "regex" => compile_untrusted_regexp(pattern)
            .is_some_and(|(regex, _)| regex.is_match(branch.as_bytes())),
        _ => false,
    }
}
