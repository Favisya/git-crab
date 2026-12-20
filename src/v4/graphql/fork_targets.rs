//! Namespace selector for GitLab CE's projects/forks/new application.
use super::{ApiRequest, graphql_error, sidebar::Namespace};
use crate::{
    access::internal,
    project_contribution,
    projects::creation_permissions,
    v4::{Project, groups},
};
use async_graphql::{Context, Result, SimpleObject};

#[derive(SimpleObject)]
pub(super) struct NamespaceConnection {
    nodes: Vec<Namespace>,
}

pub(super) async fn resolve(
    ctx: &Context<'_>,
    project: &Project,
    search: Option<String>,
) -> Result<NamespaceConnection> {
    let request = ctx.data::<ApiRequest>()?;
    let actor = &request.actor;
    if !project_contribution::allowed(actor, project.code_visible()) {
        return Ok(NamespaceConnection { nodes: vec![] });
    }
    let db = &request.app.db;
    let groups = groups::profile_group_nodes(db, actor, search.clone())
        .await
        .map_err(graphql_error)?;
    let mut conn = db
        .acquire()
        .await
        .map_err(internal)
        .map_err(graphql_error)?;
    let user = groups::lookup(&mut conn, actor, actor, false)
        .await
        .map_err(graphql_error)?;
    let ids = std::iter::once(user.id)
        .chain(groups.iter().map(|g| g.id))
        .collect::<Vec<_>>();
    let allowed = creation_permissions(&mut conn, actor, &ids)
        .await
        .map_err(graphql_error)?;
    let mut nodes = Vec::new();
    if allowed.get(&user.id) == Some(&true)
        && search.is_none_or(|q| {
            let q = q.to_lowercase();
            user.name.to_lowercase().contains(&q) || user.full_path.to_lowercase().contains(&q)
        })
    {
        nodes.push(Namespace::Personal(user));
    }
    nodes.extend(
        groups
            .into_iter()
            .filter(|g| allowed.get(&g.id) == Some(&true))
            .map(Namespace::Group),
    );
    Ok(NamespaceConnection { nodes })
}
