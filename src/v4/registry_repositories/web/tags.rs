use super::{ApiRequest, ContainerRepository, Rows, Window, graphql_error, internal, provider};
use crate::v4::registry_repositories::rules;
use async_graphql::{Context, Enum, Result, SimpleObject};

impl ContainerRepository {
    pub(super) async fn entries(&self, req: &ApiRequest) -> Result<&Vec<provider::Tag>> {
        self.tags
            .get_or_try_init(|| async {
                let origin = req
                    .app
                    .registry_api_url
                    .as_ref()
                    .ok_or_else(|| graphql_error(provider::unavailable()))?;
                let token = crate::container_registry::repository_pull_token(
                    &req.app,
                    &req.actor,
                    &self.path,
                    self.row.project.id,
                )
                .await
                .map_err(graphql_error)?;
                let tags = provider::tags(origin, &self.path, &token, provider::Mode::Offset)
                    .await
                    .map_err(graphql_error)?;
                Ok(tags.entries)
            })
            .await
    }
}

#[derive(Enum, Clone, Copy, PartialEq, Eq)]
pub(super) enum ContainerRepositoryTagSort {
    NameAsc,
    NameDesc,
    PublishedAtAsc,
    PublishedAtDesc,
    PublishedAsc,
    PublishedDesc,
    CreatedAsc,
    CreatedDesc,
}
#[derive(SimpleObject)]
struct ContainerProtectionAccessLevel {
    minimum_access_level_for_push: String,
    minimum_access_level_for_delete: String,
}
#[derive(SimpleObject)]
struct ContainerReferrer {
    artifact_type: String,
    digest: String,
}
#[derive(SimpleObject)]
struct ContainerTagPermissions {
    destroy_container_repository_tag: bool,
}
#[derive(SimpleObject)]
#[graphql(name = "ContainerRepositoryTag")]
pub(super) struct Tag {
    digest: Option<String>,
    location: String,
    path: String,
    name: String,
    revision: Option<String>,
    short_revision: Option<String>,
    created_at: Option<String>,
    published_at: Option<String>,
    total_size: Option<i64>,
    media_type: Option<String>,
    user_permissions: ContainerTagPermissions,
    protection: Option<ContainerProtectionAccessLevel>,
    referrers: Option<Vec<ContainerReferrer>>,
}

pub(super) async fn list(
    ctx: &Context<'_>,
    repository: &ContainerRepository,
    name: Option<String>,
    sort: Option<ContainerRepositoryTagSort>,
    window: Window,
) -> Result<Rows<Tag>> {
    use ContainerRepositoryTagSort::*;
    let req = ctx.data::<ApiRequest>()?;
    let entries = repository.entries(req).await?;
    let name = name.unwrap_or_default().to_lowercase();
    let mut filtered = entries
        .iter()
        .filter(|tag| tag.name.to_lowercase().contains(&name))
        .collect::<Vec<_>>();
    let sort = sort.unwrap_or(NameAsc);
    match sort {
        NameAsc | NameDesc => filtered.sort_unstable_by_key(|tag| &tag.name),
        CreatedAsc | CreatedDesc => {
            filtered.sort_unstable_by_key(|tag| (tag.created_at, &tag.name))
        }
        _ => filtered.sort_unstable_by_key(|tag| (tag.published_at, &tag.name)),
    }
    if matches!(
        sort,
        NameDesc | CreatedDesc | PublishedAtDesc | PublishedDesc
    ) {
        filtered.reverse();
    }
    let mut db = req
        .app
        .db
        .acquire()
        .await
        .map_err(|e| graphql_error(internal(e)))?;
    let rules = rules::read(&mut db, repository.row.project.id)
        .await
        .map_err(graphql_error)?;
    let patterns = rules
        .iter()
        .map(|rule| rules::pattern(&rule.tag_name_pattern))
        .collect::<crate::access::WebResult<Vec<_>>>()
        .map_err(graphql_error)?;
    let total = filtered.len() as i64;
    let nodes = filtered
        .into_iter()
        .skip(window.offset as usize)
        .take(window.limit as usize)
        .map(|tag| {
            let mut push = 0;
            let mut delete = 0;
            for (regex, rule) in patterns.iter().zip(&rules) {
                if regex.is_match(&tag.name) {
                    push = push.max(rule.minimum_access_level_for_push);
                    delete = delete.max(rule.minimum_access_level_for_delete);
                }
            }
            let protection = (push != 0 || delete != 0).then(|| ContainerProtectionAccessLevel {
                minimum_access_level_for_push: rules::Minimum::label(push).to_ascii_uppercase(),
                minimum_access_level_for_delete: rules::Minimum::label(delete).to_ascii_uppercase(),
            });
            Tag {
                digest: tag.digest.clone(),
                location: format!("{}:{}", repository.location, tag.name),
                path: format!("{}:{}", repository.path, tag.name),
                name: tag.name.clone(),
                revision: None,
                short_revision: None,
                created_at: tag.created_at.map(|t| t.to_rfc3339()),
                published_at: tag.published_at.map(|t| t.to_rfc3339()),
                total_size: None,
                media_type: None,
                user_permissions: ContainerTagPermissions {
                    destroy_container_repository_tag: false,
                },
                protection,
                referrers: None,
            }
        });
    Ok(window.results(total, nodes))
}
