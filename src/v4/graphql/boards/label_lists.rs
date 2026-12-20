use super::{ApiRequest, BoardObject, Context, Result, graphql_error, internal, window};
use crate::v4::boards::lists::{BoardList, SELECT, VISIBLE, text_color};
use async_graphql::{
    ID, InputValueError, InputValueResult, Scalar, ScalarType, SimpleObject, Value,
    connection::{self, Connection, Edge, OpaqueCursor},
};

pub(in crate::v4::graphql) mod cards;

const GLOBAL_PREFIX: &str = "gid://gitlab/List/";

pub(in crate::v4::graphql) struct ListId(pub(super) i64);

#[Scalar(name = "ListID")]
impl ScalarType for ListId {
    fn parse(value: Value) -> InputValueResult<Self> {
        let Value::String(value) = value else {
            return Err(InputValueError::expected_type(value));
        };
        value
            .strip_prefix(GLOBAL_PREFIX)
            .and_then(|id| id.parse().ok())
            .filter(|id| *id > 0)
            .map(Self)
            .ok_or_else(|| InputValueError::custom("Invalid List global ID"))
    }

    fn to_value(&self) -> Value {
        Value::String(format!("{GLOBAL_PREFIX}{}", self.0))
    }
}

#[derive(async_graphql::NewType)]
#[graphql(name = "LabelID")]
struct LabelId(ID);

#[derive(SimpleObject)]
#[graphql(name = "Label")]
pub(in crate::v4::graphql) struct LabelObject {
    id: LabelId,
    title: String,
    color: String,
    text_color: &'static str,
    description: Option<String>,
    description_html: Option<String>,
    archived: bool,
    lock_on_merge: bool,
}

impl LabelObject {
    pub(in crate::v4::graphql) fn new(
        id: i64,
        group_id: Option<i64>,
        title: String,
        color: String,
        description: String,
        archived: bool,
    ) -> Self {
        let model = if group_id.is_some() {
            "GroupLabel"
        } else {
            "ProjectLabel"
        };
        Self {
            id: LabelId(ID(format!("gid://gitlab/{model}/{id}"))),
            title,
            text_color: text_color(&color),
            color,
            description_html: Some(crate::v4::labels::description_html(&description)),
            description: Some(description),
            archived,
            lock_on_merge: false,
        }
    }
}

#[derive(SimpleObject)]
#[graphql(name = "BoardList", complex)]
pub(in crate::v4::graphql) struct ListObject {
    #[graphql(skip)]
    board_id: i64,
    #[graphql(skip)]
    list_id: i64,
    #[graphql(skip)]
    issue_filters: Option<cards::CardFilters>,
    id: ID,
    title: String,
    position: Option<i64>,
    list_type: String,
    collapsed: Option<bool>,
    label: Option<LabelObject>,
}

impl ListObject {
    pub(super) fn new(
        board_id: i64,
        row: BoardList,
        filters: Option<cards::CardFilters>,
        collapsed: bool,
    ) -> Self {
        Self {
            board_id,
            list_id: row.id,
            issue_filters: filters,
            id: ID(format!("{GLOBAL_PREFIX}{}", row.id)),
            title: row.name.clone(),
            position: row.position,
            list_type: row.kind,
            collapsed: Some(collapsed),
            label: row.label_id.map(|id| {
                LabelObject::new(
                    id,
                    row.label_group_id,
                    row.name,
                    row.color,
                    row.description,
                    row.archived,
                )
            }),
        }
    }
}

pub(super) struct ListPage {
    pub(super) after: Option<String>,
    pub(super) before: Option<String>,
    pub(super) first: Option<i32>,
    pub(super) last: Option<i32>,
}

pub(super) async fn read(
    ctx: &Context<'_>,
    board: &BoardObject,
    id: Option<ListId>,
    filters: Option<cards::CardFilters>,
    page: ListPage,
) -> Result<Connection<OpaqueCursor<i64>, ListObject>> {
    let request = ctx.data::<ApiRequest>()?;
    let selection = ctx.look_ahead();
    let with_cards = selection.field("nodes").field("issues").exists()
        || selection
            .field("edges")
            .field("node")
            .field("issues")
            .exists();
    let id = id.map(|id| id.0);
    connection::query(
        page.after,page.before,page.first,page.last,
        |after: Option<OpaqueCursor<i64>>, before: Option<OpaqueCursor<i64>>, first, last| async move {
            let mut tx = crate::v4::issues::snapshot(&request.app.db).await.map_err(graphql_error)?;
            let query = format!("{SELECT} WHERE x.board_id=$1 AND ($2::bigint IS NULL OR x.id=$2) AND {VISIBLE}");
            let total: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM ({query}) lists"))
                .bind(board.board_id).bind(id).fetch_one(&mut *tx).await.map_err(|error|graphql_error(internal(error)))?;
            let first = if with_cards && last.is_none() { Some(first.unwrap_or(50).min(50)) } else { first };
            let last = if with_cards { last.map(|limit| limit.min(50)) } else { last };
            let (start,end) = window(total,after,before,first,last);
            let rows: Vec<BoardList> = sqlx::query_as(&format!("{query}
                ORDER BY CASE x.kind WHEN 'backlog' THEN 0 WHEN 'closed' THEN 2 ELSE 1 END,x.position,x.id
                LIMIT $3 OFFSET $4"
            )).bind(board.board_id).bind(id).bind(end-start).bind(start)
                .fetch_all(&mut *tx).await.map_err(|error|graphql_error(internal(error)))?;
            let ids: Vec<_> = rows.iter().map(|row| row.id).collect();
            let collapsed: std::collections::HashSet<i64> = sqlx::query_scalar(
                "SELECT list_id FROM collapsed_board_lists WHERE username=$1 AND list_id=ANY($2)")
                .bind(&request.actor).bind(&ids)
                .fetch_all(&mut *tx).await.map_err(|error|graphql_error(internal(error)))?
                .into_iter().collect();
            tx.commit().await.map_err(|error|graphql_error(internal(error)))?;
            let mut page = Connection::new(start>0,end<total);
            page.edges.extend(rows.into_iter().enumerate().map(|(index,row)| {
                let hidden=collapsed.contains(&row.id);
                Edge::new(OpaqueCursor(start+index as i64+1),ListObject::new(board.board_id,row,filters.clone(),hidden))
            }));
            Ok::<_,async_graphql::Error>(page)
        }
    ).await
}
