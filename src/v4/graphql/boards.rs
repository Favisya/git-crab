use super::{ApiRequest, Context, Result, graphql_error, internal};
use crate::v4::{boards as storage, group_planning::Scope, groups};
use async_graphql::{
    ComplexObject, ID, InputObject, InputValueError, InputValueResult, Object, Scalar, ScalarType,
    SimpleObject, Value,
    connection::{self, Connection, Edge, OpaqueCursor},
};

pub(super) mod actions;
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

pub(super) async fn recent(
    ctx: &Context<'_>,
    scope: Scope,
) -> Result<Connection<OpaqueCursor<i64>, BoardObject>> {
    let request = ctx.data::<ApiRequest>()?;
    let boards:Vec<storage::Board>=sqlx::query_as(
        "SELECT b.id,b.name,b.hide_backlog_list,b.hide_closed_list FROM project_boards b
         JOIN board_visits v ON v.board_id=b.id
         WHERE v.username=$1 AND (b.project_id=$2 OR b.group_id=$3) ORDER BY v.visited_at DESC LIMIT 10"
    ).bind(&request.actor).bind(scope.project()).bind(scope.group())
        .fetch_all(&request.app.db).await.map_err(internal).map_err(graphql_error)?;
    let mut page = Connection::new(false, false);
    page.edges.extend(
        boards
            .into_iter()
            .enumerate()
            .map(|(index, row)| Edge::new(OpaqueCursor(index as i64 + 1), BoardObject::new(row))),
    );
    Ok(page)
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

    async fn recent_issue_boards(
        &self,
        ctx: &Context<'_>,
    ) -> Result<Connection<OpaqueCursor<i64>, BoardObject>> {
        recent(ctx, Scope::Group(self.0.id)).await
    }

    async fn projects(
        &self,
        ctx: &Context<'_>,
        search: Option<String>,
        after: Option<String>,
        first: Option<i32>,
        include_subgroups: Option<bool>,
        with_issues_enabled: Option<bool>,
    ) -> Result<super::projects::ProjectConnection> {
        let mut query = super::projects::Query {
            search,
            with_issues_enabled,
            ..Default::default()
        };
        if include_subgroups.unwrap_or_default() {
            query.scope = Some(super::projects::UserScope::Group(self.0.id));
        } else {
            query.namespace_path = Some(ID(self.0.full_path.clone()));
        }
        query.load(ctx, after, None, first, None).await
    }

    async fn labels(
        &self,
        ctx: &Context<'_>,
        search_term: Option<String>,
        include_ancestor_groups: Option<bool>,
        include_descendant_groups: Option<bool>,
        only_group_labels: Option<bool>,
        search_in: Option<Vec<super::work_items::create::LabelSearchIn>>,
    ) -> Result<super::mr_list::item::LabelConnection> {
        let req = ctx.data::<ApiRequest>()?;
        let (title, description) = super::work_items::create::LabelSearchIn::fields(search_in);
        let rows = sqlx::query_as(
            "SELECT l.id,l.group_id,l.name,l.color,l.description,l.archived FROM project_labels l
             JOIN namespaces n ON n.id=$1
             WHERE (l.group_id=n.id OR ($2 AND n.traversal_ids @> ARRAY[l.group_id])
             OR ($4 AND EXISTS(SELECT FROM namespaces g WHERE g.id=l.group_id
                 AND g.traversal_ids @> ARRAY[n.id]
                 AND (g.visibility='public' OR (g.visibility='internal' AND forge_can_read_internal($6))
                    OR EXISTS(SELECT FROM namespace_membership a WHERE a.namespace_id=g.id AND a.actor=$6))))
             OR (NOT $5 AND EXISTS(SELECT FROM forge_visible_projects($6) p
                 WHERE p.id=l.project_id AND forge_project_in_group(p.id,n.id))))
             AND NOT l.archived AND (($7 AND strpos(lower(l.name),lower($3))>0)
                OR ($8 AND strpos(lower(l.description),lower($3))>0))
             ORDER BY lower(l.name),l.id LIMIT 100",
        )
        .bind(self.0.id)
        .bind(include_ancestor_groups.unwrap_or_default())
        .bind(search_term.unwrap_or_default())
        .bind(include_descendant_groups.unwrap_or_default())
        .bind(only_group_labels.unwrap_or_default())
        .bind(&req.actor)
        .bind(title)
        .bind(description)
        .fetch_all(&req.app.db)
        .await
        .map_err(internal)
        .map_err(graphql_error)?;
        Ok(super::work_items::create::Label::connection(rows))
    }

    async fn milestones(
        &self,
        ctx: &Context<'_>,
        search_title: Option<String>,
        include_ancestors: Option<bool>,
        include_descendants: Option<bool>,
        #[graphql(name = "sort")] _sort: Option<super::work_items::create::MilestoneSort>,
        state: Option<super::work_items::create::MilestoneStateEnum>,
    ) -> Result<super::work_items::create::MilestoneConnection> {
        use super::work_items::create::{MilestoneConnection, MilestoneStateEnum};
        let req = ctx.data::<ApiRequest>()?;
        let state = match state {
            Some(MilestoneStateEnum::Active) => Some("active"),
            Some(MilestoneStateEnum::Closed) => Some("closed"),
            _ => None,
        };
        let rows: Vec<(serde_json::Value, String)> = sqlx::query_as(
            "SELECT m.data,coalesce(p.owner||'/'||p.name,g.full_path) FROM milestone_details m
             JOIN namespaces n ON n.id=$1
             LEFT JOIN namespaces g ON g.id=m.group_id
             LEFT JOIN forge_visible_projects($6) p ON $3 AND p.id=m.project_id
             WHERE (g.id=n.id OR ($2 AND n.traversal_ids @> ARRAY[g.id])
              OR (p.id IS NOT NULL AND forge_project_in_group(p.id,n.id))
              OR ($3 AND g.traversal_ids @> ARRAY[n.id] AND
                   (g.visibility='public' OR (g.visibility='internal' AND forge_can_read_internal($6))
                    OR EXISTS(SELECT FROM namespace_membership a WHERE a.namespace_id=g.id AND a.actor=$6))))
             AND ($4::text IS NULL OR m.state=$4) AND strpos(lower(m.title),lower($5))>0
             ORDER BY (m.data->>'expired')::boolean, m.due_date,m.id LIMIT 100",
        )
        .bind(self.0.id)
        .bind(include_ancestors.unwrap_or_default())
        .bind(include_descendants.unwrap_or_default())
        .bind(state)
        .bind(search_title.unwrap_or_default())
        .bind(&req.actor)
        .fetch_all(&req.app.db)
        .await
        .map_err(internal)
        .map_err(graphql_error)?;
        Ok(MilestoneConnection {
            nodes: rows
                .iter()
                .filter_map(|(row, path)| label_lists::cards::CardMilestone::from_data(path, row))
                .collect(),
        })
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
