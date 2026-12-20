use super::{
    ApiRequest, graphql_error,
    project_id::ProjectId,
    work_items::detail::{awards::AwardEmojiConnection, notes::DiscussionConnection},
};
use async_graphql::{
    Context, ID, InputObject, InputValueError, InputValueResult, Result, Scalar, ScalarType,
    SimpleObject, Value,
};

pub(super) struct NamespaceId(String);

#[Scalar(name = "NamespaceID")]
impl ScalarType for NamespaceId {
    fn parse(value: Value) -> InputValueResult<Self> {
        match value {
            Value::String(s) => Ok(Self(s)),
            v => Err(InputValueError::expected_type(v)),
        }
    }
    fn to_value(&self) -> Value {
        Value::String(self.0.clone())
    }
}

const PREFIX: &str = "gid://gitlab/WikiPage::Meta/";
struct MetaId(i64);
#[Scalar(name = "WikiPageMetaID")]
impl ScalarType for MetaId {
    fn parse(value: Value) -> InputValueResult<Self> {
        let Value::String(s) = value else {
            return Err(InputValueError::expected_type(value));
        };
        s.strip_prefix(PREFIX)
            .and_then(|v| v.parse().ok())
            .filter(|v| *v > 0)
            .map(Self)
            .ok_or_else(|| InputValueError::custom("Invalid wiki page ID"))
    }
    fn to_value(&self) -> Value {
        Value::String(format!("{PREFIX}{}", self.0))
    }
}
#[derive(SimpleObject)]
struct WikiPagePermissions {
    mark_note_as_internal: bool,
    award_emoji: bool,
}
#[derive(SimpleObject)]
pub(super) struct WikiPageMeta {
    id: ID,
    title: String,
    subscribed: bool,
    award_emoji: AwardEmojiConnection,
    user_permissions: WikiPagePermissions,
    discussions: DiscussionConnection,
}

impl WikiPageMeta {
    async fn new(req: &ApiRequest, (id, title, subscribed): (i64, String, bool)) -> Result<Self> {
        let (award_emoji, discussions, allowed, internal) =
            super::work_items::detail::notes::wiki::read(req, id).await?;
        Ok(Self {
            id: ID(format!("{PREFIX}{id}")),
            title,
            subscribed,
            award_emoji,
            user_permissions: WikiPagePermissions {
                mark_note_as_internal: internal,
                award_emoji: allowed,
            },
            discussions,
        })
    }
}
pub(super) async fn read(
    ctx: &Context<'_>,
    project: Option<ProjectId>,
    slug: Option<String>,
) -> Result<Option<WikiPageMeta>> {
    let (Some(project), Some(slug)) = (project, slug) else {
        return Ok(None);
    };
    let req = ctx.data::<ApiRequest>()?;
    let row = crate::v4::wiki::metadata(&req.app, &req.headers, project.number(), &slug)
        .await
        .map_err(graphql_error)?;
    match row {
        Some(row) => WikiPageMeta::new(req, row).await.map(Some),
        None => Ok(None),
    }
}
#[derive(InputObject)]
pub(super) struct WikiPageSubscribeInput {
    id: MetaId,
    subscribed: bool,
    client_mutation_id: Option<String>,
}
#[derive(SimpleObject)]
pub(super) struct WikiPageSubscribePayload {
    wiki_page: WikiPageMeta,
    errors: Vec<String>,
    client_mutation_id: Option<String>,
}

pub(super) async fn subscribe(
    ctx: &Context<'_>,
    input: WikiPageSubscribeInput,
) -> Result<WikiPageSubscribePayload> {
    let req = ctx.data::<ApiRequest>()?;
    let title = crate::v4::wiki::subscribe(&req.app, &req.headers, input.id.0, input.subscribed)
        .await
        .map_err(graphql_error)?;
    Ok(WikiPageSubscribePayload {
        wiki_page: WikiPageMeta::new(req, (input.id.0, title, input.subscribed)).await?,
        errors: vec![],
        client_mutation_id: input.client_mutation_id,
    })
}
