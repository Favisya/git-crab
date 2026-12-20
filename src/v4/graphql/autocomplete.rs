use super::{
    ApiRequest, ScheduleOwner, graphql_error,
    mr_list::{self, MergeRequestId, item::UserMergeRequestInteraction},
    pipeline_header::{UserStatus, UserType},
};
use crate::{
    access::internal,
    v4::{group_planning::Scope, profiles::PUBLIC_EMAIL},
};
use async_graphql::{Context, ID, Interface, Object, Result, ScalarType};
use std::collections::{BTreeSet, HashMap};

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
    Current(CurrentUser),
    Autocomplete(AutocompletedUser),
}

// CE gives the signed-in viewer a distinct GraphQL type. Reuse the account
// resolvers so dashboard, token and snippet permissions stay in one place.
#[derive(async_graphql::SimpleObject)]
pub(super) struct CurrentUser {
    #[graphql(flatten)]
    pub(super) user: ScheduleOwner,
}

impl std::ops::Deref for CurrentUser {
    type Target = ScheduleOwner;

    fn deref(&self) -> &Self::Target {
        &self.user
    }
}

// Keep the autocomplete schema independent of the current user's dashboard.
// Flattening UserCore here makes field registration depend on schema traversal order.
pub(super) struct AutocompletedUser {
    user: ScheduleOwner,
    interactions: HashMap<i64, UserMergeRequestInteraction>,
}

#[Object]
impl AutocompletedUser {
    async fn id(&self) -> &ID {
        &self.user.id
    }
    async fn merge_request_interaction(
        &self,
        id: MergeRequestId,
    ) -> Option<&UserMergeRequestInteraction> {
        self.interactions.get(&id.0)
    }
    async fn name(&self) -> &String {
        &self.user.name
    }
    async fn username(&self) -> &String {
        &self.user.username
    }
    #[graphql(name = "type")]
    async fn user_type(&self) -> &UserType {
        &self.user.user_type
    }
    async fn avatar_url(&self) -> &Option<String> {
        &self.user.avatar_url
    }
    async fn web_path(&self) -> &String {
        &self.user.web_path
    }
    async fn web_url(&self, ctx: &Context<'_>) -> Result<String> {
        self.user.web_url(ctx).await
    }
    async fn status(&self, ctx: &Context<'_>) -> Result<Option<UserStatus>> {
        self.user.status(ctx).await
    }
    async fn composite_identity_enforced(&self) -> &bool {
        &self.user.composite_identity_enforced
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
    let mut users = rows
        .iter()
        .map(|(id, username, name)| AutocompletedUser {
            user: ScheduleOwner::account(&request.app, *id, username.clone(), name.clone()),
            interactions: HashMap::new(),
        })
        .collect::<Vec<_>>();
    // Load each referenced merge request once for the candidate list. Holding a
    // separate repository permit per user would exhaust the transfer limit.
    if let Scope::Project(project_id) = scope {
        let ids = ctx
            .look_ahead()
            .field("mergeRequestInteraction")
            .selection_fields()
            .into_iter()
            .filter_map(|field| field.arguments().ok())
            .flatten()
            .filter(|(key, _)| key.as_str() == "id")
            .filter_map(|(_, value)| MergeRequestId::parse(value).ok().map(|id| id.0))
            .collect::<BTreeSet<_>>();
        for id in ids {
            let Some(mr) = mr_list::by_id(ctx, MergeRequestId(id)).await? else {
                continue;
            };
            if mr.project_id() != project_id {
                continue;
            }
            for (user, (user_id, username, name)) in users.iter_mut().zip(&rows) {
                let member = mr
                    .review_user(ctx, *user_id, username, name.clone())
                    .await?;
                if let Some(interaction) = member.merge_request_interaction {
                    user.interactions.insert(id, interaction);
                }
            }
        }
    }
    Ok(Some(users))
}
