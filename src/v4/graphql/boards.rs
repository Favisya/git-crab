use super::{ApiRequest, Context, Result, graphql_error, internal};
use crate::v4::{boards as storage, group_planning::Scope, groups};
use async_graphql::{
    ComplexObject, ID, InputObject, InputValueError, InputValueResult, Object, Scalar, ScalarType,
    SimpleObject, Value,
    connection::{self, Connection, Edge, OpaqueCursor},
};

pub(super) mod label_lists;
pub(super) use label_lists::cards::{MoveInput, MovePayload, move_card};

const GLOBAL_PREFIX: &str = "gid://gitlab/Board/";
const PAGE_LIMIT: usize = 2000;

pub(super) struct BoardId(pub(super) i64);

#[Scalar(name = "BoardID")]
impl ScalarType for BoardId {
    fn parse(value: Value) -> InputValueResult<Self> {
        let Value::String(value) = value else {
            return Err(InputValueError::expected_type(value));
        };
        value
            .strip_prefix(GLOBAL_PREFIX)
            .and_then(|id| id.parse().ok())
            .filter(|id| *id > 0)
            .map(Self)
            .ok_or_else(|| InputValueError::custom("Invalid Board global ID"))
    }

    fn to_value(&self) -> Value {
        Value::String(format!("{GLOBAL_PREFIX}{}", self.0))
    }
}

#[derive(SimpleObject)]
#[graphql(name = "Board", complex)]
pub(super) struct BoardObject {
    #[graphql(skip)]
    board_id: i64,
    id: ID,
    name: Option<String>,
    hide_backlog_list: Option<bool>,
    hide_closed_list: Option<bool>,
}

impl BoardObject {
    fn new(row: storage::Board) -> Self {
        Self {
            board_id: row.id,
            id: ID(format!("{GLOBAL_PREFIX}{}", row.id)),
            name: Some(row.name),
            hide_backlog_list: Some(row.hide_backlog_list),
            hide_closed_list: Some(row.hide_closed_list),
        }
    }
}

#[ComplexObject]
impl BoardObject {
    #[allow(clippy::too_many_arguments)]
    #[graphql(complexity = "10 + child_complexity")]
    async fn lists(
        &self,
        ctx: &Context<'_>,
        id: Option<label_lists::ListId>,
        issue_filters: Option<label_lists::cards::CardFilters>,
        after: Option<String>,
        before: Option<String>,
        first: Option<i32>,
        last: Option<i32>,
    ) -> Result<Option<Connection<OpaqueCursor<i64>, label_lists::ListObject>>> {
        let page = label_lists::ListPage {
            after,
            before,
            first,
            last,
        };
        label_lists::read(ctx, self, id, issue_filters, page)
            .await
            .map(Some)
    }
}

pub(in crate::v4) fn window(
    total: i64,
    after: Option<OpaqueCursor<i64>>,
    before: Option<OpaqueCursor<i64>>,
    first: Option<usize>,
    last: Option<usize>,
) -> (i64, i64) {
    let start = after.map_or(0, |cursor| cursor.0.clamp(0, total));
    let end = before.map_or(total, |cursor| {
        cursor.0.saturating_sub(1).clamp(start, total)
    });
    let size = first.or(last).unwrap_or(PAGE_LIMIT).min(PAGE_LIMIT) as i64;
    if last.is_some() {
        (start.max(end - size), end)
    } else {
        (start, end.min(start + size))
    }
}

pub(super) async fn detail(
    ctx: &Context<'_>,
    scope: Scope,
    id: BoardId,
) -> Result<Option<BoardObject>> {
    let request = ctx.data::<ApiRequest>()?;
    let mut conn = request
        .app
        .db
        .acquire()
        .await
        .map_err(|error| graphql_error(internal(error)))?;
    let row = storage::find(&mut conn, scope, id.0)
        .await
        .map_err(graphql_error)?;
    Ok(row.map(BoardObject::new))
}

pub(super) async fn list(
    ctx: &Context<'_>,
    scope: Scope,
    id: Option<BoardId>,
    after: Option<String>,
    before: Option<String>,
    first: Option<i32>,
    last: Option<i32>,
) -> Result<Connection<OpaqueCursor<i64>, BoardObject>> {
    let request = ctx.data::<ApiRequest>()?;
    let id = id.map(|id| id.0);
    connection::query(
        after,before,first,last,
        |after: Option<OpaqueCursor<i64>>, before: Option<OpaqueCursor<i64>>, first, last| async move {
            let mut tx = crate::v4::issues::snapshot(&request.app.db).await.map_err(graphql_error)?;
            const FILTER: &str = "FROM project_boards WHERE (project_id=$1 OR group_id=$2)
                AND ($3::bigint IS NULL OR id=$3)";
            let total: i64 = sqlx::query_scalar(&format!("SELECT count(*) {FILTER}"))
                .bind(scope.project()).bind(scope.group()).bind(id)
                .fetch_one(&mut *tx).await.map_err(|error| graphql_error(internal(error)))?;
            let (start,end) = window(total,after,before,first,last);
            let rows: Vec<storage::Board> = sqlx::query_as(&format!(
                "SELECT id,name,hide_backlog_list,hide_closed_list {FILTER} ORDER BY lower(name),id LIMIT $4 OFFSET $5"
            )).bind(scope.project()).bind(scope.group()).bind(id).bind(end-start).bind(start)
               .fetch_all(&mut *tx).await.map_err(|error| graphql_error(internal(error)))?;
            tx.commit().await.map_err(|error| graphql_error(internal(error)))?;
            let mut page = Connection::new(start>0,end<total);
            page.edges.extend(rows.into_iter().enumerate().map(|(index,row)| {
                Edge::new(OpaqueCursor(start+index as i64+1), BoardObject::new(row))
            }));
            Ok::<_,async_graphql::Error>(page)
        }
    ).await
}

pub(super) struct GroupObject(pub(super) groups::Namespace);

#[derive(SimpleObject)]
struct CustomEmoji {
    id: ID,
    name: String,
    url: String,
}

pub(super) async fn group(ctx: &Context<'_>, full_path: ID) -> Result<Option<GroupObject>> {
    let request = ctx.data::<ApiRequest>()?;
    let mut conn = request
        .app
        .db
        .acquire()
        .await
        .map_err(|error| graphql_error(internal(error)))?;
    match groups::planning(&mut conn, &request.actor, &full_path).await {
        Ok(group) => Ok(Some(GroupObject(group))),
        Err(error) if error.0 == axum::http::StatusCode::NOT_FOUND => Ok(None),
        Err(error) => Err(graphql_error(error)),
    }
}

#[Object(name = "Group")]
impl GroupObject {
    async fn visibility(&self) -> &str {
        &self.0.visibility
    }

    async fn can_push_initial_commit(&self) -> bool {
        self.0.can_push_initial_commit()
    }

    async fn package_settings(
        &self,
        ctx: &Context<'_>,
    ) -> Result<Option<super::package_settings::Settings>> {
        let scope = super::package_settings::SettingsScope::Namespace(self.0.id);
        super::package_settings::read(ctx, scope).await
    }

    async fn id(&self) -> ID {
        ID(format!("gid://gitlab/Group/{}", self.0.id))
    }

    async fn autocomplete_users(
        &self,
        ctx: &Context<'_>,
        search: Option<String>,
    ) -> Result<Option<Vec<super::autocomplete::AutocompletedUser>>> {
        super::autocomplete::users(ctx, Scope::Group(self.0.id), search).await
    }

    async fn full_path(&self) -> &str {
        &self.0.full_path
    }

    async fn name(&self) -> &str {
        &self.0.name
    }
    async fn full_name(&self) -> &str {
        &self.0.full_name
    }
    async fn avatar_url(&self) -> Option<&str> {
        None
    }

    async fn web_url(&self, ctx: &Context<'_>) -> Result<String> {
        let request = ctx.data::<ApiRequest>()?;
        Ok(groups::web_url(&request.app, "group", &self.0.full_path))
    }

    async fn projects_count(&self, ctx: &Context<'_>) -> Result<i64> {
        let request = ctx.data::<ApiRequest>()?;
        sqlx::query_scalar("SELECT count(*) FROM forge_visible_projects($1) WHERE namespace_id=$2")
            .bind(&request.actor)
            .bind(self.0.id)
            .fetch_one(&request.app.db)
            .await
            .map_err(|error| graphql_error(internal(error)))
    }

    async fn descendant_groups_count(&self, ctx: &Context<'_>) -> Result<i64> {
        let request = ctx.data::<ApiRequest>()?;
        sqlx::query_scalar(
            "SELECT count(*) FROM namespaces n WHERE n.kind='group'
         AND n.id<>$2 AND $2=ANY(n.traversal_ids) AND (n.visibility='public' OR EXISTS(
           SELECT FROM namespace_membership m WHERE m.namespace_id=n.id AND m.actor=$1))",
        )
        .bind(&request.actor)
        .bind(self.0.id)
        .fetch_one(&request.app.db)
        .await
        .map_err(|error| graphql_error(internal(error)))
    }

    async fn custom_emoji(
        &self,
        #[graphql(name = "after")] _after: Option<String>,
        #[graphql(name = "before")] _before: Option<String>,
        #[graphql(name = "first")] _first: Option<i32>,
        #[graphql(name = "last")] _last: Option<i32>,
        #[graphql(name = "includeAncestorGroups", default)] _include_ancestor_groups: bool,
    ) -> Option<Connection<OpaqueCursor<i64>, CustomEmoji>> {
        // GitCrab does not store group custom emoji. The ordinary picker can use the built-in catalog.
        None
    }

    async fn board(&self, ctx: &Context<'_>, id: BoardId) -> Result<Option<BoardObject>> {
        detail(ctx, Scope::Group(self.0.id), id).await
    }

    async fn boards(
        &self,
        ctx: &Context<'_>,
        id: Option<BoardId>,
        after: Option<String>,
        before: Option<String>,
        first: Option<i32>,
        last: Option<i32>,
    ) -> Result<Option<Connection<OpaqueCursor<i64>, BoardObject>>> {
        list(ctx, Scope::Group(self.0.id), id, after, before, first, last)
            .await
            .map(Some)
    }
}

#[derive(InputObject)]
pub(super) struct CreateBoardInput {
    group_path: Option<ID>,
    project_path: Option<ID>,
    name: String,
    hide_backlog_list: Option<bool>,
    hide_closed_list: Option<bool>,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(super) struct CreateBoardPayload {
    board: Option<BoardObject>,
    errors: Vec<&'static str>,
    client_mutation_id: Option<String>,
}

pub(super) async fn create(
    ctx: &Context<'_>,
    input: CreateBoardInput,
) -> Result<CreateBoardPayload> {
    let request = ctx.data::<ApiRequest>()?;
    let (parent, path) = match (&input.project_path, &input.group_path) {
        (Some(path), None) => (storage::Parent::Project, path),
        (None, Some(path)) => (storage::Parent::Group, path),
        _ => {
            return Err(async_graphql::Error::new(
                "Provide a group path or a project path",
            ));
        }
    };
    let (scope, _, mut tx) = storage::writer(&request.app, &request.headers, path, parent)
        .await
        .map_err(graphql_error)?;
    let mut payload = CreateBoardPayload {
        board: None,
        errors: Vec::new(),
        client_mutation_id: input.client_mutation_id,
    };
    if let Some(reason) = storage::invalid_name(&input.name) {
        payload.errors.push(reason);
        return Ok(payload);
    }
    if let Some(group) = scope.group() {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT FROM project_boards WHERE group_id=$1)")
                .bind(group)
                .fetch_one(&mut *tx)
                .await
                .map_err(|error| graphql_error(internal(error)))?;
        if exists {
            payload
                .errors
                .push("You don't have the permission to create a board for this resource.");
            return Ok(payload);
        }
    }
    let mut row = storage::insert(&mut tx, scope, input.name)
        .await
        .map_err(graphql_error)?;
    row.hide_backlog_list = input.hide_backlog_list.unwrap_or_default();
    row.hide_closed_list = input.hide_closed_list.unwrap_or_default();
    if row.hide_backlog_list || row.hide_closed_list {
        sqlx::query(
            "UPDATE project_boards SET hide_backlog_list=$2,hide_closed_list=$3 WHERE id=$1",
        )
        .bind(row.id)
        .bind(row.hide_backlog_list)
        .bind(row.hide_closed_list)
        .execute(&mut *tx)
        .await
        .map_err(|error| graphql_error(internal(error)))?;
    }
    tx.commit()
        .await
        .map_err(|error| graphql_error(internal(error)))?;
    payload.board = Some(BoardObject::new(row));
    Ok(payload)
}
