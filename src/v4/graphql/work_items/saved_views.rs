use super::{WorkItemSort, preferences::valid_project_settings};
use crate::{
    access::{authenticated_v4, internal, lock_token, missing},
    v4::{
        Project, VISIBLE_PROJECTS, find_from,
        graphql::{ApiRequest, Time, graphql_error, pipeline_header::PipelineUser},
    },
};
use async_graphql::{
    Context, Enum, Error, ID, InputObject, InputValueError, InputValueResult, Result, Scalar,
    ScalarType, SimpleObject, Value,
    connection::{CursorType, OpaqueCursor, PageInfo},
};
use chrono::{DateTime, Utc};
use serde_json::Value as Json;
use sqlx::PgConnection;
use uuid::Uuid;

const ID_PREFIX: &str = "gid://gitlab/WorkItems::SavedViews::SavedView/";
pub(in crate::v4::graphql) const SUBSCRIPTION_LIMIT: i64 = 5;
pub(super) const MINIMUM_WRITE_ROLE: i32 = 15;

#[derive(Clone, Copy)]
pub(in crate::v4::graphql) struct WorkItemsSavedViewsSavedViewId(i64);

#[Scalar(name = "WorkItemsSavedViewsSavedViewID")]
impl ScalarType for WorkItemsSavedViewsSavedViewId {
    fn parse(value: Value) -> InputValueResult<Self> {
        let Value::String(value) = value else {
            return Err(InputValueError::expected_type(value));
        };
        value
            .strip_prefix(ID_PREFIX)
            .and_then(|id| id.parse().ok())
            .filter(|id| *id > 0)
            .map(Self)
            .ok_or_else(|| InputValueError::custom("Invalid saved view ID"))
    }

    fn to_value(&self) -> Value {
        Value::String(format!("{ID_PREFIX}{}", self.0))
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
pub(in crate::v4::graphql) enum WorkItemsSavedViewsSort {
    Id,
    RelativePosition,
    NameAsc,
    UpdatedAsc,
    UpdatedDesc,
    CreatedAsc,
    CreatedDesc,
    #[graphql(name = "updated_asc")]
    UpdatedAscLegacy,
    #[graphql(name = "updated_desc")]
    UpdatedDescLegacy,
    #[graphql(name = "created_asc")]
    CreatedAscLegacy,
    #[graphql(name = "created_desc")]
    CreatedDescLegacy,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct WorkItemSavedViewTypeConnection {
    nodes: Vec<WorkItemSavedViewType>,
    page_info: PageInfo,
}

impl WorkItemSavedViewTypeConnection {
    // Saved views are stored at project scope only.
    pub(in crate::v4::graphql) fn empty() -> Self {
        Self {
            nodes: Vec::new(),
            page_info: PageInfo {
                start_cursor: None,
                end_cursor: None,
                has_previous_page: false,
                has_next_page: false,
            },
        }
    }
}

#[derive(SimpleObject)]
struct WorkItemSavedViewType {
    id: WorkItemsSavedViewsSavedViewId,
    name: String,
    description: Option<String>,
    display_settings: Json,
    filters: Json,
    sort: Option<WorkItemSort>,
    subscribed: bool,
    is_private: bool,
    updated_at: Time,
    author: PipelineUser,
    last_updated_by: PipelineUser,
    user_permissions: SavedViewPermissions,
}

#[derive(SimpleObject)]
struct SavedViewPermissions {
    update_saved_view: bool,
    delete_saved_view: bool,
    update_saved_view_visibility: bool,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    name: String,
    description: Option<String>,
    display_settings: Json,
    filters: Json,
    sort: String,
    is_private: bool,
    subscribed: bool,
    updated_at: DateTime<Utc>,
    author: String,
    author_id: i64,
    author_name: String,
    author_has_avatar: bool,
    last_updated_by: String,
    updater_id: i64,
    updater_name: String,
    updater_has_avatar: bool,
}

impl Row {
    fn object(self, request: &ApiRequest, level: i32) -> Result<WorkItemSavedViewType> {
        let author = self.author == request.actor;
        let editable = level >= MINIMUM_WRITE_ROLE && (!self.is_private || author);
        Ok(WorkItemSavedViewType {
            id: WorkItemsSavedViewsSavedViewId(self.id),
            name: self.name,
            description: self.description,
            display_settings: self.display_settings,
            filters: self.filters,
            sort: Some(super::preferences::stored_sort(self.sort)?),
            subscribed: self.subscribed,
            is_private: self.is_private,
            updated_at: Time::millis(self.updated_at),
            author: PipelineUser::account(
                &request.app,
                self.author_id,
                self.author,
                self.author_name,
            )
            .with_uploaded_avatar(self.author_has_avatar),
            last_updated_by: PipelineUser::account(
                &request.app,
                self.updater_id,
                self.last_updated_by,
                self.updater_name,
            )
            .with_uploaded_avatar(self.updater_has_avatar),
            user_permissions: SavedViewPermissions {
                update_saved_view: editable,
                delete_saved_view: if self.is_private { author } else { editable },
                update_saved_view_visibility: editable && author,
            },
        })
    }
}

const SELECT: &str = "SELECT s.*, sub.saved_view_id IS NOT NULL AS subscribed,
    a.api_id AS author_id,coalesce(a.display_name,a.username) AS author_name,
    EXISTS(SELECT FROM account_avatars WHERE username=a.username) AS author_has_avatar,
    u.api_id AS updater_id,coalesce(u.display_name,u.username) AS updater_name,
    EXISTS(SELECT FROM account_avatars WHERE username=u.username) AS updater_has_avatar
    FROM work_item_saved_views s
    JOIN accounts a ON a.username=s.author
    JOIN accounts u ON u.username=s.last_updated_by
    LEFT JOIN work_item_saved_view_subscriptions sub
       ON sub.project_id=s.project_id AND sub.saved_view_id=s.id AND sub.username=$2";

pub(in crate::v4::graphql) struct ListPage {
    pub(in crate::v4::graphql) first: Option<i32>,
    pub(in crate::v4::graphql) after: Option<String>,
}

pub(in crate::v4::graphql) async fn list(
    ctx: &Context<'_>,
    project: &Project,
    id: Option<WorkItemsSavedViewsSavedViewId>,
    subscribed_only: Option<bool>,
    sort: Option<WorkItemsSavedViewsSort>,
    search: Option<String>,
    page: ListPage,
) -> Result<WorkItemSavedViewTypeConnection> {
    let request = ctx.data::<ApiRequest>()?;
    let limit = page.first.unwrap_or(20);
    if !(1..=100).contains(&limit) {
        return Err(Error::new("Invalid saved view page size"));
    }
    let offset = page
        .after
        .as_deref()
        .map(OpaqueCursor::<i64>::decode_cursor)
        .transpose()
        .map_err(|_| Error::new("Invalid saved view cursor"))?
        .map_or(0, |cursor| cursor.0);
    if !(0..=1_000_000).contains(&offset) {
        return Err(Error::new("Invalid saved view cursor"));
    }
    let order = match sort.unwrap_or(WorkItemsSavedViewsSort::Id) {
        WorkItemsSavedViewsSort::Id
        | WorkItemsSavedViewsSort::CreatedAsc
        | WorkItemsSavedViewsSort::CreatedAscLegacy => "s.id",
        WorkItemsSavedViewsSort::CreatedDesc | WorkItemsSavedViewsSort::CreatedDescLegacy => {
            "s.id DESC"
        }
        WorkItemsSavedViewsSort::RelativePosition => "sub.subscribed_at NULLS LAST,s.id",
        WorkItemsSavedViewsSort::NameAsc => "lower(s.name),s.id",
        WorkItemsSavedViewsSort::UpdatedAsc | WorkItemsSavedViewsSort::UpdatedAscLegacy => {
            "s.updated_at,s.id"
        }
        WorkItemsSavedViewsSort::UpdatedDesc | WorkItemsSavedViewsSort::UpdatedDescLegacy => {
            "s.updated_at DESC,s.id DESC"
        }
    };
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "{SELECT} WHERE s.project_id=$1 AND $2<>'' AND (NOT s.is_private OR s.author=$2)
         AND ($3::bigint IS NULL OR s.id=$3) AND (NOT $4 OR sub.saved_view_id IS NOT NULL)
         AND ($5::text IS NULL OR strpos(lower(s.name),lower($5))>0 OR strpos(lower(s.description),lower($5))>0)
         ORDER BY {order} LIMIT $6 OFFSET $7",
    )).bind(project.id).bind(&request.actor).bind(id.map(|id| id.0))
        .bind(subscribed_only.unwrap_or(false)).bind(search).bind(i64::from(limit)+1).bind(offset)
        .fetch_all(&request.app.db).await.map_err(internal).map_err(graphql_error)?;
    let next = rows.len() > limit as usize;
    let level = project
        .direct_level
        .max(project.group_level)
        .unwrap_or_default();
    let nodes = rows
        .into_iter()
        .take(limit as usize)
        .map(|row| row.object(request, level))
        .collect::<Result<Vec<_>>>()?;
    let end = offset + nodes.len() as i64;
    Ok(WorkItemSavedViewTypeConnection {
        page_info: PageInfo {
            start_cursor: (!nodes.is_empty()).then(|| OpaqueCursor(offset).encode_cursor()),
            end_cursor: (!nodes.is_empty()).then(|| OpaqueCursor(end).encode_cursor()),
            has_previous_page: offset > 0,
            has_next_page: next,
        },
        nodes,
    })
}

#[derive(Clone)]
struct WorkItemSavedViewFilterInput(Json);

// The pinned browser passes filter objects as variables. Keep the saved JSON
// intact so it can be used by the same list controls after navigation.
#[Scalar]
impl ScalarType for WorkItemSavedViewFilterInput {
    fn parse(value: Value) -> InputValueResult<Self> {
        let json = value.into_json().map_err(InputValueError::custom)?;
        if !json.is_object() || json.to_string().len() > 8192 {
            return Err(InputValueError::custom("Invalid saved view filters"));
        }
        Ok(Self(json))
    }

    fn to_value(&self) -> Value {
        Value::from_json(self.0.clone()).unwrap_or_default()
    }
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct WorkItemSavedViewCreateInput {
    namespace_path: ID,
    name: String,
    description: Option<String>,
    filters: WorkItemSavedViewFilterInput,
    display_settings: Json,
    sort: WorkItemSort,
    private: Option<bool>,
    is_private: Option<bool>,
    client_mutation_id: Option<String>,
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct WorkItemSavedViewUpdateInput {
    id: WorkItemsSavedViewsSavedViewId,
    name: Option<String>,
    description: Option<String>,
    filters: Option<WorkItemSavedViewFilterInput>,
    display_settings: Option<Json>,
    sort: Option<WorkItemSort>,
    private: Option<bool>,
    is_private: Option<bool>,
    client_mutation_id: Option<String>,
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct WorkItemSavedViewSubscribeInput {
    id: WorkItemsSavedViewsSavedViewId,
    client_mutation_id: Option<String>,
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct WorkItemSavedViewUnsubscribeInput {
    id: WorkItemsSavedViewsSavedViewId,
    client_mutation_id: Option<String>,
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct WorkItemSavedViewDeleteInput {
    id: WorkItemsSavedViewsSavedViewId,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct WorkItemSavedViewPayload {
    saved_view: Option<WorkItemSavedViewType>,
    errors: Vec<String>,
    client_mutation_id: Option<String>,
}

impl WorkItemSavedViewPayload {
    fn invalid(message: &str, client_mutation_id: Option<String>) -> Self {
        Self {
            saved_view: None,
            errors: vec![message.to_owned()],
            client_mutation_id,
        }
    }

    fn ok(saved_view: Option<WorkItemSavedViewType>, client_mutation_id: Option<String>) -> Self {
        Self {
            saved_view,
            errors: Vec::new(),
            client_mutation_id,
        }
    }
}

async fn transaction(request: &ApiRequest) -> Result<sqlx::Transaction<'static, sqlx::Postgres>> {
    let (actor, token) = authenticated_v4(&request.app.db, &request.headers)
        .await
        .map_err(graphql_error)?;
    let mut tx = request
        .app
        .db
        .begin()
        .await
        .map_err(internal)
        .map_err(graphql_error)?;
    lock_token(&mut tx, &actor, &token)
        .await
        .map_err(graphql_error)?;
    Ok(tx)
}

#[derive(sqlx::FromRow)]
struct Access {
    project_id: Uuid,
    is_private: bool,
    author: String,
    level: i32,
}

async fn permitted_project(
    db: &mut PgConnection,
    actor: &str,
    id: WorkItemsSavedViewsSavedViewId,
) -> Result<Access> {
    sqlx::query_as(
        "SELECT s.project_id,s.is_private,s.author,greatest(p.direct_level,p.group_level,0) AS level
         FROM work_item_saved_views s
         JOIN forge_visible_projects($1) p ON p.id=s.project_id WHERE s.id=$2
         AND (NOT s.is_private OR s.author=$1) FOR UPDATE OF s",
    )
    .bind(actor)
    .bind(id.0)
    .fetch_optional(db)
    .await
    .map_err(internal)
    .map_err(graphql_error)?
    .ok_or_else(|| graphql_error(missing()))
}

async fn object(
    db: &mut PgConnection,
    request: &ApiRequest,
    project: Uuid,
    id: i64,
    level: i32,
) -> Result<WorkItemSavedViewType> {
    let row: Row = sqlx::query_as(&format!("{SELECT} WHERE s.project_id=$1 AND s.id=$3"))
        .bind(project)
        .bind(&request.actor)
        .bind(id)
        .fetch_one(db)
        .await
        .map_err(internal)
        .map_err(graphql_error)?;
    row.object(request, level)
}

pub(in crate::v4::graphql) async fn create(
    ctx: &Context<'_>,
    input: WorkItemSavedViewCreateInput,
) -> Result<WorkItemSavedViewPayload> {
    let request = ctx.data::<ApiRequest>()?;
    let mut tx = transaction(request).await?;
    let project = find_from(
        &request.app,
        &request.actor,
        &input.namespace_path,
        VISIBLE_PROJECTS,
    )
    .await
    .map_err(graphql_error)?;
    let level = project
        .direct_level
        .max(project.group_level)
        .unwrap_or_default();
    if level < MINIMUM_WRITE_ROLE {
        return Err(graphql_error(missing()));
    }
    if input.private.is_some() && input.is_private.is_some()
        || !valid_text(Some(&input.name), input.description.as_deref())
        || !valid_project_settings(&input.display_settings)
    {
        return Ok(WorkItemSavedViewPayload::invalid(
            "Invalid saved view details",
            input.client_mutation_id,
        ));
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO work_item_saved_views(project_id,author,last_updated_by,name,description,filters,display_settings,sort,is_private)
         VALUES($1,$2,$2,$3,$4,$5,$6,$7,$8) RETURNING id",
    ).bind(project.id).bind(&request.actor).bind(input.name.trim()).bind(input.description)
       .bind(input.filters.0).bind(input.display_settings).bind(super::preferences::sort_name(input.sort))
       .bind(input.is_private.or(input.private).unwrap_or(true)).fetch_one(&mut *tx).await
       .map_err(internal).map_err(graphql_error)?;
    set_subscription(&mut tx, &request.actor, project.id, id, true).await?;
    let item = object(&mut tx, request, project.id, id, level).await?;
    tx.commit().await.map_err(internal).map_err(graphql_error)?;
    Ok(WorkItemSavedViewPayload::ok(
        Some(item),
        input.client_mutation_id,
    ))
}

pub(in crate::v4::graphql) async fn update(
    ctx: &Context<'_>,
    input: WorkItemSavedViewUpdateInput,
) -> Result<WorkItemSavedViewPayload> {
    let request = ctx.data::<ApiRequest>()?;
    let mut tx = transaction(request).await?;
    let access = permitted_project(&mut tx, &request.actor, input.id).await?;
    let project = access.project_id;
    let private = input.is_private.or(input.private);
    if access.level < MINIMUM_WRITE_ROLE || (private.is_some() && access.author != request.actor) {
        return Err(graphql_error(missing()));
    }
    if input.private.is_some() && input.is_private.is_some()
        || !valid_text(input.name.as_deref(), input.description.as_deref())
        || input
            .display_settings
            .as_ref()
            .is_some_and(|settings| !valid_project_settings(settings))
    {
        return Ok(WorkItemSavedViewPayload::invalid(
            "Invalid saved view details",
            input.client_mutation_id,
        ));
    }
    sqlx::query(
        "UPDATE work_item_saved_views SET last_updated_by=$3,
         name=coalesce($4,name),description=coalesce($5,description),filters=coalesce($6,filters),
         display_settings=coalesce($7,display_settings),sort=coalesce($8,sort),is_private=coalesce($9,is_private),
         updated_at=clock_timestamp() WHERE project_id=$1 AND id=$2",
    ).bind(project).bind(input.id.0).bind(&request.actor).bind(input.name.as_deref().map(str::trim))
       .bind(input.description).bind(input.filters.map(|filters| filters.0)).bind(input.display_settings)
       .bind(input.sort.map(super::preferences::sort_name)).bind(private).execute(&mut *tx).await
       .map_err(internal).map_err(graphql_error)?;
    if private == Some(true) {
        sqlx::query("DELETE FROM work_item_saved_view_subscriptions WHERE project_id=$1 AND saved_view_id=$2 AND username<>$3")
            .bind(project).bind(input.id.0).bind(&request.actor).execute(&mut *tx).await
            .map_err(internal).map_err(graphql_error)?;
    }
    let item = object(&mut tx, request, project, input.id.0, access.level).await?;
    tx.commit().await.map_err(internal).map_err(graphql_error)?;
    Ok(WorkItemSavedViewPayload::ok(
        Some(item),
        input.client_mutation_id,
    ))
}

pub(in crate::v4::graphql) async fn delete(
    ctx: &Context<'_>,
    input: WorkItemSavedViewDeleteInput,
) -> Result<WorkItemSavedViewPayload> {
    let request = ctx.data::<ApiRequest>()?;
    let mut tx = transaction(request).await?;
    let access = permitted_project(&mut tx, &request.actor, input.id).await?;
    let project = access.project_id;
    if !access.is_private && access.level < MINIMUM_WRITE_ROLE {
        return Err(graphql_error(missing()));
    }
    let item = object(&mut tx, request, project, input.id.0, access.level).await?;
    sqlx::query("DELETE FROM work_item_saved_views WHERE project_id=$1 AND id=$2")
        .bind(project)
        .bind(input.id.0)
        .execute(&mut *tx)
        .await
        .map_err(internal)
        .map_err(graphql_error)?;
    tx.commit().await.map_err(internal).map_err(graphql_error)?;
    Ok(WorkItemSavedViewPayload::ok(
        Some(item),
        input.client_mutation_id,
    ))
}

pub(in crate::v4::graphql) async fn subscribe(
    ctx: &Context<'_>,
    input: WorkItemSavedViewSubscribeInput,
) -> Result<WorkItemSavedViewPayload> {
    change_subscription(ctx, input.id, input.client_mutation_id, true).await
}

pub(in crate::v4::graphql) async fn unsubscribe(
    ctx: &Context<'_>,
    input: WorkItemSavedViewUnsubscribeInput,
) -> Result<WorkItemSavedViewPayload> {
    change_subscription(ctx, input.id, input.client_mutation_id, false).await
}

async fn change_subscription(
    ctx: &Context<'_>,
    id: WorkItemsSavedViewsSavedViewId,
    mutation: Option<String>,
    subscribe: bool,
) -> Result<WorkItemSavedViewPayload> {
    let request = ctx.data::<ApiRequest>()?;
    let mut tx = transaction(request).await?;
    let access = permitted_project(&mut tx, &request.actor, id).await?;
    let project = access.project_id;
    if subscribe && !set_subscription(&mut tx, &request.actor, project, id.0, false).await? {
        return Ok(WorkItemSavedViewPayload::invalid(
            "Maximum saved view subscriptions reached",
            mutation,
        ));
    } else if !subscribe {
        sqlx::query("DELETE FROM work_item_saved_view_subscriptions WHERE username=$1 AND project_id=$2 AND saved_view_id=$3")
            .bind(&request.actor).bind(project).bind(id.0).execute(&mut *tx).await
            .map_err(internal).map_err(graphql_error)?;
    }
    let item = object(&mut tx, request, project, id.0, access.level).await?;
    tx.commit().await.map_err(internal).map_err(graphql_error)?;
    Ok(WorkItemSavedViewPayload::ok(Some(item), mutation))
}

async fn set_subscription(
    db: &mut PgConnection,
    actor: &str,
    project: Uuid,
    id: i64,
    auto_unsubscribe: bool,
) -> Result<bool> {
    // Serialize each user's limit and ordering even across two browser sessions.
    sqlx::query("SELECT FROM accounts WHERE username=$1 FOR NO KEY UPDATE")
        .bind(actor)
        .execute(&mut *db)
        .await
        .map_err(internal)
        .map_err(graphql_error)?;
    let (count, present): (i64, bool) = sqlx::query_as(
        "SELECT count(*),coalesce(bool_or(saved_view_id=$3),false)
         FROM work_item_saved_view_subscriptions WHERE username=$1 AND project_id=$2",
    )
    .bind(actor)
    .bind(project)
    .bind(id)
    .fetch_one(&mut *db)
    .await
    .map_err(internal)
    .map_err(graphql_error)?;
    if present {
        return Ok(true);
    }
    if count >= SUBSCRIPTION_LIMIT {
        if !auto_unsubscribe {
            return Ok(false);
        }
        sqlx::query("DELETE FROM work_item_saved_view_subscriptions WHERE username=$1 AND project_id=$2 AND saved_view_id=(
            SELECT s.saved_view_id FROM work_item_saved_view_subscriptions s WHERE s.username=$1 AND s.project_id=$2
            ORDER BY subscribed_at DESC,saved_view_id DESC LIMIT 1)")
            .bind(actor).bind(project).execute(&mut *db).await.map_err(internal).map_err(graphql_error)?;
    }
    sqlx::query("INSERT INTO work_item_saved_view_subscriptions(username,project_id,saved_view_id) VALUES($1,$2,$3)")
        .bind(actor).bind(project).bind(id).execute(db).await.map_err(internal).map_err(graphql_error)?;
    Ok(true)
}

fn valid_text(name: Option<&str>, description: Option<&str>) -> bool {
    name.is_none_or(|name| {
        !name.trim().is_empty() && name.trim().chars().count() <= 140 && !name.contains('\0')
    }) && description
        .is_none_or(|description| description.chars().count() <= 140 && !description.contains('\0'))
}
