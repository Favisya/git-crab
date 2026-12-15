use super::{ApiRequest, Time, graphql_error};
use crate::{
    access::{WebError, internal},
    projects::git,
    repository::Repo,
    review_sources,
    reviews::Revisions,
};
use async_graphql::{Enum, Error, Result};
use axum::http::StatusCode;
use chrono::{Duration, Utc};
use std::collections::{HashMap, HashSet};
use tokio::time::timeout;
use uuid::Uuid;

const CANDIDATE_LIMIT: usize = 64;
const PATH_OUTPUT_LIMIT: u64 = 256 * 1024;

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
#[graphql(name = "MergeRequestState")]
pub(super) enum State {
    #[graphql(name = "opened")]
    Opened,
    #[graphql(name = "closed")]
    Closed,
    #[graphql(name = "merged")]
    Merged,
    #[graphql(name = "locked")]
    Locked,
    #[graphql(name = "all")]
    All,
}

#[derive(sqlx::FromRow)]
struct Candidate {
    id: Uuid,
    source_branch: String,
    target_branch: String,
    fork: bool,
}

impl Candidate {
    fn source_ref(&self) -> String {
        if self.fork {
            review_sources::reference(self.id)
        } else {
            branch_ref(&self.source_branch)
        }
    }

    fn closed_ref(&self) -> String {
        format!("refs/forge/closed/{}", self.id)
    }

    fn merged_ref(&self) -> String {
        format!("refs/forge/merged/{}/head", self.id)
    }
}

fn branch_ref(branch: &str) -> String {
    format!("refs/heads/{branch}")
}

pub(super) async fn matching_ids(
    request: &ApiRequest,
    repo: &Repo,
    state: Option<State>,
    target_branches: Option<&[String]>,
    path: String,
    created_after: Option<Time>,
) -> Result<Vec<Uuid>> {
    if path.trim().is_empty() {
        return Err(Error::new("This merge request count requires blobPath"));
    }
    let Some(branches) = target_branches.filter(|values| !values.is_empty()) else {
        return Err(Error::new(
            "targetBranches field must be specified to filter by blobPath",
        ));
    };
    let Some(state) = state else {
        return Err(Error::new(
            "state field must be specified to filter by blobPath",
        ));
    };
    let Some(Time(since, _)) = created_after else {
        return Err(Error::new(
            "createdAfter field must be specified to filter by blobPath",
        ));
    };
    if since <= Utc::now() - Duration::days(30) {
        return Err(Error::new(
            "createdAfter must be within the last 30 days to filter by blobPath",
        ));
    }
    if state != State::Opened {
        return Err(Error::new(
            "This merge request count requires the opened state",
        ));
    }
    if branches.len() > 16 || path.len() > 4096 {
        return Err(Error::new(
            "Merge request path filter exceeds the preview limit",
        ));
    }
    timeout(
        std::time::Duration::from_secs(8),
        find_matches(request, repo, branches, since, path.as_bytes()),
    )
    .await
    .map_err(|_| Error::new("Merge request path count timed out"))?
}

async fn find_matches(
    request: &ApiRequest,
    repo: &Repo,
    branches: &[String],
    since: chrono::DateTime<Utc>,
    path: &[u8],
) -> Result<Vec<Uuid>> {
    // Historical imports carry only closed or merged state. Live fork reviews use
    // the proposal already published in the target repository by normal MR writes.
    let candidates: Vec<Candidate> = sqlx::query_as(
        "SELECT r.id,r.source_branch,r.target_branch,s.review_id IS NOT NULL AS fork
         FROM reviews r LEFT JOIN review_sources s ON s.review_id=r.id
         WHERE r.project_id=$1 AND r.created_at >= $2 AND r.target_branch=ANY($3)
           AND r.imported_state IS NULL AND s.detached IS DISTINCT FROM TRUE
         LIMIT $4",
    )
    .bind(repo.id)
    .bind(since)
    .bind(branches)
    .bind((CANDIDATE_LIMIT + 1) as i64)
    .fetch_all(&request.app.db)
    .await
    .map_err(|error| graphql_error(internal(error)))?;
    if candidates.len() > CANDIDATE_LIMIT {
        return Err(Error::new(
            "Merge request candidates exceed the preview limit",
        ));
    }
    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    let names: HashSet<_> = candidates
        .iter()
        .flat_map(|candidate| {
            [
                candidate.source_ref(),
                branch_ref(&candidate.target_branch),
                candidate.closed_ref(),
                candidate.merged_ref(),
            ]
        })
        .collect();
    let mut args = vec!["for-each-ref", "--format=%(refname) %(objectname)"];
    args.extend(names.iter().map(String::as_str));
    let bytes = repo
        .read(&args, PATH_OUTPUT_LIMIT)
        .await
        .map_err(graphql_error)?;
    let refs: HashMap<_, _> = std::str::from_utf8(&bytes)
        .map_err(|error| graphql_error(internal(error)))?
        .lines()
        .filter_map(|line| line.split_once(' '))
        .collect();
    let mut matched = HashMap::new();
    let mut ids = Vec::new();
    for candidate in candidates {
        if refs.contains_key(candidate.closed_ref().as_str())
            || refs.contains_key(candidate.merged_ref().as_str())
        {
            continue;
        }
        let base = refs.get(branch_ref(&candidate.target_branch).as_str());
        let head = refs.get(candidate.source_ref().as_str());
        let (Some(&base), Some(&head)) = (base, head) else {
            return Err(Error::new("Merge request diff snapshot is unavailable"));
        };
        let found = if let Some(&known) = matched.get(&(base, head)) {
            known
        } else {
            let found = touches_path(repo, base, head, path)
                .await
                .map_err(graphql_error)?;
            matched.insert((base, head), found);
            found
        };
        if found {
            ids.push(candidate.id);
        }
    }
    Ok(ids)
}

async fn touches_path(
    repo: &Repo,
    base: &str,
    head: &str,
    path: &[u8],
) -> crate::access::WebResult<bool> {
    let tips = Revisions {
        base: base.to_owned(),
        head: head.to_owned(),
    };
    let ancestor = super::super::review_changes::common_ancestor(repo, &tips)
        .await?
        .ok_or(WebError(
            StatusCode::CONFLICT,
            "Merge request branches have no common ancestor",
        ))?;
    let (status, diff) = repo
        .run(
            git(),
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--find-renames",
                "-l0",
                "--name-status",
                "-z",
                &ancestor,
                head,
                "--",
            ],
            PATH_OUTPUT_LIMIT,
        )
        .await?;
    if !status.success() {
        return Err(internal("git merge request path diff failed"));
    }
    old_path_matches(&diff, path)
}

fn old_path_matches(diff: &[u8], path: &[u8]) -> crate::access::WebResult<bool> {
    if diff.is_empty() {
        return Ok(false);
    }
    let invalid = || internal("invalid git name-status output");
    let mut fields = diff
        .strip_suffix(b"\0")
        .ok_or_else(invalid)?
        .split(|byte| *byte == 0);
    let mut found = false;
    while let Some(status) = fields.next() {
        let old_path = fields
            .next()
            .filter(|name| !name.is_empty())
            .ok_or_else(invalid)?;
        match status.first() {
            Some(b'R' | b'C') => {
                fields
                    .next()
                    .filter(|name| !name.is_empty())
                    .ok_or_else(invalid)?;
            }
            Some(b'A' | b'M' | b'D' | b'T') => {}
            _ => return Err(invalid()),
        }
        found |= old_path == path;
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::old_path_matches;

    #[test]
    fn exact_old_paths_include_renames_and_added_files() {
        let diff = b"R100\0README.md\0RENAMED.md\0A\0new.txt\0";
        assert!(old_path_matches(diff, b"README.md").unwrap_or(false));
        assert!(old_path_matches(diff, b"new.txt").unwrap_or(false));
        assert!(!old_path_matches(diff, b"RENAMED.md").unwrap_or(true));
        assert!(!old_path_matches(diff, b"readme.md").unwrap_or(true));
        assert!(old_path_matches(b"R100\0old\0", b"old").is_err());
    }
}
