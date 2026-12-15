use super::{Pagination, Window};
use crate::{
    access::{Permission, internal},
    reviews::Status,
    v4::{
        Project,
        graphql::{ApiRequest, Pipeline, PipelineConnection, graphql_error, pipeline_needs},
        issues,
        merge_request_pipeline::queue,
        merge_requests::{self, REVIEW_PIPELINES, Row},
    },
};
use async_graphql::{
    Context, Enum, Error, ID, Result, SimpleObject,
    connection::{CursorType, OpaqueCursor, PageInfo},
};

const MAX_PIPELINES: i64 = 500;
const PIPELINE_ID_PREFIX: &str = "gid://gitlab/Ci::Pipeline/";

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
#[graphql(name = "CiPipelineCreationStatus")]
enum CreationStatus {
    InProgress,
    Succeeded,
    Failed,
}

#[derive(SimpleObject)]
#[graphql(name = "CiPipelineCreationRequest")]
pub(in crate::v4::graphql) struct PipelineCreationRequest {
    id: Option<String>,
    status: CreationStatus,
    error: Option<String>,
    user_initiated: bool,
    pipeline_id: Option<ID>,
    pipeline: Option<Pipeline>,
}

impl PipelineCreationRequest {
    async fn load(ctx: &Context<'_>, project: &Project, row: queue::Request) -> Result<Self> {
        let request = ctx.data::<ApiRequest>()?;
        let lookahead = ctx.look_ahead();
        let selection = lookahead.field("pipeline");
        let pipeline = match row.pipeline_id.filter(|_| selection.exists()) {
            Some(id) => {
                let iid = sqlx::query_scalar(
                    "SELECT iid FROM ci_pipelines WHERE id=$1 AND project_id=$2",
                )
                .bind(id)
                .bind(project.id)
                .fetch_optional(&request.app.db)
                .await
                .map_err(internal)
                .map_err(graphql_error)?;
                match iid {
                    Some(iid) => {
                        pipeline_needs::pipeline_for(request, project, iid, &selection, true)
                            .await?
                    }
                    None => None,
                }
            }
            None => None,
        };
        Ok(Self {
            id: Some(row.id.to_string()),
            status: if row.finished_at.is_none() {
                CreationStatus::InProgress
            } else if row.error.is_some() {
                CreationStatus::Failed
            } else {
                CreationStatus::Succeeded
            },
            error: row.error,
            user_initiated: row.user_initiated,
            pipeline_id: row
                .pipeline_id
                .map(|number| ID(format!("{PIPELINE_ID_PREFIX}{number}"))),
            pipeline,
        })
    }
}

pub(super) async fn creation_requests(
    ctx: &Context<'_>,
    project: &Project,
    row: &Row,
) -> Result<Vec<PipelineCreationRequest>> {
    let request = ctx.data::<ApiRequest>()?;
    let projects = merge_requests::pipeline_projects(&request.app, &request.actor, project, row)
        .await
        .map_err(graphql_error)?;
    if projects.is_empty() {
        return Ok(Vec::new());
    }
    let rows = queue::visible(&request.app, project.id, Some(row.id), None)
        .await
        .map_err(graphql_error)?;
    let mut results = Vec::with_capacity(rows.len());
    for row in rows {
        if let Some(project) = projects.iter().find(|project| project.id == row.project_id) {
            results.push(PipelineCreationRequest::load(ctx, project, row).await?);
        }
    }
    Ok(results)
}

pub(in crate::v4::graphql) async fn project_creation_request(
    ctx: &Context<'_>,
    project: &Project,
    request_id: &str,
) -> Result<Option<PipelineCreationRequest>> {
    let actor = ctx.data::<ApiRequest>()?;
    let role = Permission::from_role(&project.role).map_err(graphql_error)?;
    if role < Permission::Write {
        return Ok(None);
    }
    let Ok(id) = uuid::Uuid::parse_str(request_id) else {
        return Ok(None);
    };
    let mut rows = queue::visible(&actor.app, project.id, None, Some(id))
        .await
        .map_err(graphql_error)?;
    match rows.pop() {
        Some(row) => PipelineCreationRequest::load(ctx, project, row)
            .await
            .map(Some),
        None => Ok(None),
    }
}

pub(super) async fn list(
    ctx: &Context<'_>,
    project: &Project,
    row: &Row,
    status: &Status,
    pagination: Pagination,
    ids: Option<Vec<ID>>,
) -> Result<PipelineConnection> {
    let request = ctx.data::<ApiRequest>()?;
    let page = Window::new(pagination)?;
    let ids = ids
        .map(|ids| {
            if ids.len() > 100 {
                return Err(Error::new("Select at most 100 pipeline IDs"));
            }
            ids.iter()
                .map(|id| {
                    id.as_str()
                        .strip_prefix(PIPELINE_ID_PREFIX)
                        .unwrap_or(id.as_str())
                        .parse::<i64>()
                        .ok()
                        .filter(|id| *id > 0)
                        .ok_or_else(|| Error::new("Invalid pipeline ID"))
                })
                .collect::<Result<Vec<_>>>()
        })
        .transpose()?;
    let projects = merge_requests::pipeline_projects(&request.app, &request.actor, project, row)
        .await
        .map_err(graphql_error)?;
    if projects.is_empty() {
        return Ok(PipelineConnection::complete(Vec::new()));
    }
    let project_ids = projects
        .iter()
        .map(|project| project.id)
        .collect::<Vec<_>>();
    let head = status.revisions.as_ref().map(|refs| refs.head.as_str());
    let where_clause = format!("{REVIEW_PIPELINES} AND ($5::bigint[] IS NULL OR c.id=ANY($5))");
    let mut tx = issues::snapshot(&request.app.db)
        .await
        .map_err(graphql_error)?;
    let count: i64 = sqlx::query_scalar(&format!("SELECT count(*) {where_clause}"))
        .bind(&project_ids)
        .bind(&row.source_branch)
        .bind(row.id)
        .bind(head)
        .bind(&ids)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)
        .map_err(graphql_error)?;
    let count = count.min(MAX_PIPELINES);
    let (offset, limit) = page.bounds(count);
    let pipeline_iids: Vec<(uuid::Uuid, i64)> = sqlx::query_as(&format!(
        "SELECT c.project_id,c.iid {where_clause} ORDER BY (c.source='merge_request_event') DESC,c.id DESC LIMIT $6 OFFSET $7",
    ))
    .bind(&project_ids)
    .bind(&row.source_branch)
    .bind(row.id)
    .bind(head)
    .bind(&ids)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)
    .map_err(graphql_error)?;
    tx.commit().await.map_err(internal).map_err(graphql_error)?;
    let end = offset + pipeline_iids.len() as i64;
    let fields = ctx.look_ahead().field("nodes");
    let mut nodes = Vec::with_capacity(pipeline_iids.len());
    for (project_id, iid) in pipeline_iids {
        if let Some(project) = projects.iter().find(|project| project.id == project_id)
            && let Some(pipeline) =
                pipeline_needs::pipeline_for(request, project, iid, &fields, true).await?
        {
            nodes.push(pipeline);
        }
    }
    let has_cursor = end > offset;
    Ok(PipelineConnection {
        nodes,
        count: count as i32,
        page_info: PageInfo {
            has_previous_page: offset > 0,
            has_next_page: end < count,
            start_cursor: has_cursor.then(|| OpaqueCursor(offset).encode_cursor()),
            end_cursor: has_cursor.then(|| OpaqueCursor(end - 1).encode_cursor()),
        },
    })
}
