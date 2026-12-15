use super::{
    ApiRequest, ScheduleOwner, graphql_error,
    pipeline_header::{UserStatus, UserType},
};
use crate::{
    access::internal,
    v4::{group_planning::Scope, profiles::PUBLIC_EMAIL},
};
use async_graphql::{Context, ID, Interface, Result, SimpleObject};

// The workspace selector combines fragments on User with ones on AutocompletedUser.
#[derive(Interface)]
#[expect(
    clippy::duplicated_attributes,
    reason = "GraphQL fields share return types"
)]
#[graphql(
    field(name = "id", ty = "&ID"),
    field(name = "name", ty = "&String"),
    field(name = "username", ty = "&String"),
    field(name = "type", method = "user_type", ty = "&UserType"),
    field(name = "avatarUrl", method = "avatar_url", ty = "&Option<String>"),
    field(name = "webPath", method = "web_path", ty = "&String"),
    field(name = "webUrl", method = "web_url", ty = "String"),
    field(name = "status", ty = "Option<UserStatus>"),
    field(
        name = "compositeIdentityEnforced",
        method = "composite_identity_enforced",
        ty = "&bool"
    )
)]
pub(super) enum User {
    Core(ScheduleOwner),
    Autocomplete(AutocompletedUser),
}

#[derive(SimpleObject)]
pub(super) struct AutocompletedUser {
    #[graphql(flatten)]
    user: ScheduleOwner,
}

impl std::ops::Deref for AutocompletedUser {
    type Target = ScheduleOwner;
    fn deref(&self) -> &Self::Target {
        &self.user
    }
}

pub(super) async fn users(
    ctx: &Context<'_>,
    scope: Scope,
    search: Option<String>,
) -> Result<Option<Vec<AutocompletedUser>>> {
    let request = ctx.data::<ApiRequest>()?;
    let candidates = match scope {
        Scope::Project(_) => "SELECT actor FROM project_membership WHERE id=$1",
        Scope::Group(_) => {
            "SELECT m.actor FROM namespace_membership m
             JOIN namespaces n ON n.id=m.namespace_id WHERE $1=ANY(n.traversal_ids)
             UNION ALL
             SELECT m.actor FROM project_membership m
             JOIN namespaces n ON n.id=m.namespace_id WHERE $1=ANY(n.traversal_ids)"
        }
    };
    let sql = format!(
        "SELECT u.api_id,u.username,coalesce(u.display_name,u.username) AS name
         FROM accounts u WHERE u.username IN ({candidates})
         AND ($2='' OR strpos(lower(u.username),lower($2))>0
              OR strpos(lower(u.display_name),lower($2))>0
              OR strpos(lower({PUBLIC_EMAIL}),lower($2))>0)
         ORDER BY (lower(u.username)=lower($2)) DESC, name, u.api_id LIMIT 20"
    );
    let query = sqlx::query_as::<_, (i64, String, String)>(&sql);
    let rows = match scope {
        Scope::Project(id) => query.bind(id),
        Scope::Group(id) => query.bind(id),
    }
    .bind(search.as_deref().unwrap_or_default().trim())
    .fetch_all(&request.app.db)
    .await
    .map_err(|error| graphql_error(internal(error)))?;
    Ok(Some(
        rows.into_iter()
            .map(|(id, username, name)| AutocompletedUser {
                user: ScheduleOwner::account(&request.app, id, username, name),
            })
            .collect(),
    ))
}
