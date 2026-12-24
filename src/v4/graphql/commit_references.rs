//! Branch and tag reachability for the CE commit header.
use super::graphql_error;
use crate::repository::{LIST_LIMIT, Repo};
use crate::v4::web_repository;
use async_graphql::{Object, Result, SimpleObject};

pub(super) struct CommitReferences {
    refs: Vec<(bool, bool, String)>,
}

#[derive(SimpleObject)]
struct CommitReferenceNames {
    names: Vec<String>,
}

impl CommitReferences {
    pub(super) async fn load(repo: &Repo, reference: &str) -> Result<Self> {
        let sha = web_repository::resolve_sha(repo, reference)
            .await
            .map_err(graphql_error)?;
        let bytes = repo
            .read(
                &[
                    "for-each-ref",
                    "--contains",
                    &sha,
                    "--format=%(refname)%00%(objectname)%00%(*objectname)",
                    "refs/heads/",
                    "refs/tags/",
                ],
                LIST_LIMIT,
            )
            .await
            .map_err(graphql_error)?;
        let refs = std::str::from_utf8(&bytes)?
            .lines()
            .filter_map(|row| {
                let mut fields = row.split('\0');
                let name = fields.next()?;
                let oid = fields.next()?;
                let peeled = fields.next()?;
                let (tag, name) = if let Some(tag) = name.strip_prefix("refs/tags/") {
                    (true, tag)
                } else {
                    (false, name.strip_prefix("refs/heads/")?)
                };
                Some((tag, oid == sha || peeled == sha, name.to_string()))
            })
            .collect();
        Ok(Self { refs })
    }

    fn names(&self, tag: bool, tipped: Option<bool>, limit: Option<i32>) -> CommitReferenceNames {
        let names = self
            .refs
            .iter()
            .filter(|(is_tag, is_tip, _)| {
                *is_tag == tag && tipped.is_none_or(|value| value == *is_tip)
            })
            .take(limit.map_or(usize::MAX, |value| value.max(0) as usize))
            .map(|(_, _, name)| name.clone())
            .collect();
        CommitReferenceNames { names }
    }
}
#[Object]
impl CommitReferences {
    async fn containing_branches(
        &self,
        exclude_tipped: Option<bool>,
        limit: Option<i32>,
    ) -> CommitReferenceNames {
        self.names(
            false,
            exclude_tipped.unwrap_or_default().then_some(false),
            limit,
        )
    }
    async fn containing_tags(
        &self,
        exclude_tipped: Option<bool>,
        limit: Option<i32>,
    ) -> CommitReferenceNames {
        self.names(
            true,
            exclude_tipped.unwrap_or_default().then_some(false),
            limit,
        )
    }
    async fn tipping_branches(&self, #[graphql(default = 100)] limit: i32) -> CommitReferenceNames {
        self.names(false, Some(true), Some(limit))
    }
    async fn tipping_tags(&self, #[graphql(default = 100)] limit: i32) -> CommitReferenceNames {
        self.names(true, Some(true), Some(limit))
    }
}
