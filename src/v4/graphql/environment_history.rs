use super::{
    ApiRequest, EnvironmentObject, Project, ProjectObject, Time, environments, graphql_error,
    pipeline_header::PipelineUser,
    pipeline_needs::{self, CiJob, JobId},
    repository::last_commit::Commit,
};
use crate::{
    access::{Permission, internal},
    repository::Repo,
    v4::{lifecycle, pipeline_create, refs},
};
use async_graphql::{
    ComplexObject, Context, Enum, Error, ID, InputObject, Result, SimpleObject,
    connection::{self, Connection, Edge, OpaqueCursor},
};
use axum::http::StatusCode;
use chrono::{DateTime, SecondsFormat, Utc};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Postgres, QueryBuilder};
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

const DEPLOYMENTS: &str = "SELECT d.id,d.iid,d.environment_id,d.job_id,d.ref,d.tag,d.sha,d.status,
    d.created_at,d.updated_at,d.finished_at,d.actor FROM ci_deployment_details d";
const FINISHED_KEY: &str = "coalesce(d.finished_at,'infinity'::timestamptz)";
const REF_PATH_CHARS: &AsciiSet = &CONTROLS
    .add(b'%')
    .add(b' ')
    .add(b'#')
    .add(b'?')
    .add(b'"')
    .add(b'<')
    .add(b'>');

#[derive(Enum, Clone, Copy, Eq, PartialEq)]
pub(super) enum DeploymentStatus {
    Created,
    Running,
    Success,
    Failed,
    Canceled,
    Skipped,
    Blocked,
}

impl DeploymentStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Running => "running",
            Self::Success => "success",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Skipped => "skipped",
            Self::Blocked => "blocked",
        }
    }

    fn finished(self) -> bool {
        matches!(self, Self::Success | Self::Failed | Self::Canceled)
    }

    fn upcoming(self) -> bool {
        matches!(self, Self::Created | Self::Running | Self::Blocked)
    }
}

impl TryFrom<&str> for DeploymentStatus {
    type Error = Error;

    fn try_from(status: &str) -> Result<Self> {
        Ok(match status {
            "created" => Self::Created,
            "running" => Self::Running,
            "success" => Self::Success,
            "failed" => Self::Failed,
            "canceled" => Self::Canceled,
            "skipped" => Self::Skipped,
            "blocked" => Self::Blocked,
            _ => return Err(Error::new("Invalid deployment status")),
        })
    }
}

#[derive(Enum, Clone, Copy, Eq, PartialEq)]
#[graphql(name = "SortDirectionEnum")]
pub(super) enum SortDirection {
    Asc,
    Desc,
}

#[derive(InputObject)]
pub(super) struct DeploymentsOrderByInput {
    created_at: Option<SortDirection>,
    finished_at: Option<SortDirection>,
}

#[derive(Serialize, Deserialize)]
struct DeploymentCursor {
    #[serde(skip_serializing_if = "Option::is_none")]
    finished_at: Option<Option<String>>,
    id: String,
}

type DeploymentConnection = Connection<OpaqueCursor<DeploymentCursor>, Deployment>;

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    iid: i64,
    environment_id: i64,
    job_id: Option<i64>,
    #[sqlx(rename = "ref")]
    reference: String,
    tag: bool,
    sha: String,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    actor: String,
}

#[derive(SimpleObject)]
#[graphql(complex)]
pub(super) struct Deployment {
    id: Option<ID>,
    iid: Option<String>,
    #[graphql(name = "ref")]
    reference: Option<String>,
    ref_path: Option<String>,
    tag: Option<bool>,
    sha: Option<String>,
    created_at: Option<Time>,
    updated_at: Option<Time>,
    finished_at: Option<Time>,
    status: Option<DeploymentStatus>,
    web_path: Option<String>,
    #[graphql(skip)]
    project: Project,
    #[graphql(skip)]
    row: Row,
    #[graphql(skip)]
    commits: Option<Arc<HashMap<String, Value>>>,
}

#[derive(SimpleObject)]
struct DeploymentTag {
    name: Option<String>,
    path: Option<String>,
    web_path: Option<String>,
}

#[derive(SimpleObject)]
struct DeploymentPermissions {
    update_deployment: bool,
    destroy_deployment: bool,
}

#[derive(SimpleObject)]
struct EnvironmentPermissions {
    update_environment: bool,
    destroy_environment: bool,
    stop_environment: bool,
}

#[derive(SimpleObject)]
struct CiFreezePeriod {
    start_time: Option<Time>,
    end_time: Option<Time>,
}

#[derive(SimpleObject)]
pub(super) struct ClusterAgent {
    id: ID,
    name: Option<String>,
    web_path: Option<String>,
    project: Option<ProjectObject>,
    tokens: Option<Connection<super::EnvironmentCursor, ClusterAgentToken>>,
}

#[derive(SimpleObject)]
struct ClusterAgentToken {
    id: ID,
    last_used_at: Option<Time>,
}

#[derive(SimpleObject)]
pub(super) struct ClusterAgentAuthorizationUserAccess {
    agent: Option<ClusterAgent>,
}

pub(super) async fn deployment(
    ctx: &Context<'_>,
    project: &Project,
    iid: ID,
) -> Result<Option<Deployment>> {
    if let Err(error) = environments::permission(project, Permission::Read) {
        return if error.0 == StatusCode::FORBIDDEN {
            Ok(None)
        } else {
            Err(graphql_error(error))
        };
    }
    let Ok(iid) = iid.as_str().parse::<i64>() else {
        return Ok(None);
    };
    let request = ctx.data::<ApiRequest>()?;
    let row = sqlx::query_as(&format!("{DEPLOYMENTS} WHERE d.project_id=$1 AND d.iid=$2"))
        .bind(project.id)
        .bind(iid)
        .fetch_optional(&request.app.db)
        .await
        .map_err(db_error)?;
    row.map(|row| Deployment::new(project, row)).transpose()
}

#[ComplexObject]
impl EnvironmentObject {
    async fn last_deployment(
        &self,
        ctx: &Context<'_>,
        status: DeploymentStatus,
    ) -> Result<Option<Deployment>> {
        let sort = if status.finished() {
            "d.finished_at DESC,d.id DESC"
        } else if status.upcoming() {
            "d.id DESC"
        } else {
            return Err(Error::new(format!(
                "\"{}\" status is not supported.",
                status.as_str()
            )));
        };
        let request = ctx.data::<ApiRequest>()?;
        let row = sqlx::query_as(&format!(
            "{DEPLOYMENTS} WHERE d.project_id=$1 AND d.environment_id=$2 AND d.status=$3
             ORDER BY {sort} LIMIT 1"
        ))
        .bind(self.project.id)
        .bind(self.number)
        .bind(status.as_str())
        .fetch_optional(&request.app.db)
        .await
        .map_err(db_error)?;
        row.map(|row| Deployment::new(&self.project, row))
            .transpose()
    }

    #[allow(clippy::too_many_arguments)]
    async fn deployments(
        &self,
        ctx: &Context<'_>,
        statuses: Option<Vec<DeploymentStatus>>,
        order_by: Option<DeploymentsOrderByInput>,
        after: Option<String>,
        before: Option<String>,
        first: Option<i32>,
        last: Option<i32>,
    ) -> Result<Option<DeploymentConnection>> {
        let statuses = statuses.unwrap_or_default();
        let finished = statuses.iter().any(|status| status.finished());
        let (by_finished, direction) = match order_by {
            None => (false, SortDirection::Asc),
            Some(DeploymentsOrderByInput {
                created_at: Some(direction),
                finished_at: None,
            }) => (false, direction),
            Some(DeploymentsOrderByInput {
                created_at: None,
                finished_at: Some(direction),
            }) => {
                if !finished {
                    return Err(Error::new(
                        "`finished_at` sort requires `finished_at` filter or a filter with at least one of the finished statuses.",
                    ));
                }
                (true, direction)
            }
            _ => {
                return Err(Error::new(
                    "orderBy parameter must contain one key-value pair.",
                ));
            }
        };
        if finished && statuses.iter().any(|status| status.upcoming()) {
            return Err(Error::new(
                "finished statuses and upcoming statuses must be separately queried.",
            ));
        }
        let request = ctx.data::<ApiRequest>()?;
        let fields = ctx.look_ahead();
        let load_commits = fields.field("nodes").field("commit").exists()
            || fields.field("edges").field("node").field("commit").exists();
        let descending = direction == SortDirection::Desc;
        connection::query(
            after,
            before,
            first,
            last,
            |after, before, first, last| async move {
                let limit = first.or(last).unwrap_or(100).min(100);
                let backwards = last.is_some();
                let mut query = QueryBuilder::<Postgres>::new(DEPLOYMENTS);
                query
                    .push(" WHERE d.project_id=")
                    .push_bind(self.project.id)
                    .push(" AND d.environment_id=")
                    .push_bind(self.number);
                if !statuses.is_empty() {
                    let names: Vec<_> =
                        statuses.into_iter().map(DeploymentStatus::as_str).collect();
                    query.push(" AND d.status=ANY(").push_bind(names).push(")");
                }
                let has_after = after.is_some();
                let has_before = before.is_some();
                for (bound, less) in [(after, descending), (before, !descending)] {
                    if let Some(OpaqueCursor(key)) = bound {
                        let DeploymentCursor { id, finished_at } = key;
                        let id = id
                            .parse::<i64>()
                            .ok()
                            .filter(|id| *id > 0)
                            .ok_or_else(|| Error::new("Please provide a valid cursor"))?;
                        let comparison = if less { "<" } else { ">" };
                        if by_finished {
                            let finished_at = finished_at
                                .flatten()
                                .map(|timestamp| {
                                    DateTime::parse_from_str(&timestamp, "%Y-%m-%d %H:%M:%S%.f %z")
                                        .map(|date| date.to_utc())
                                        .map_err(|_| Error::new("Please provide a valid cursor"))
                                })
                                .transpose()?;
                            query
                                .push(format!(" AND ({FINISHED_KEY},d.id){comparison}(coalesce("))
                                .push_bind(finished_at)
                                .push(",'infinity'::timestamptz),")
                                .push_bind(id)
                                .push(")");
                        } else {
                            query.push(format!(" AND d.id{comparison}")).push_bind(id);
                        }
                    }
                }
                let order = if descending ^ backwards {
                    "DESC"
                } else {
                    "ASC"
                };
                query.push(" ORDER BY ");
                if by_finished {
                    query.push(format!("{FINISHED_KEY} {order},"));
                }
                query
                    .push(format!("d.id {order} LIMIT "))
                    .push_bind((limit + 1) as i64);
                let mut rows: Vec<Row> = query
                    .build_query_as()
                    .fetch_all(&request.app.db)
                    .await
                    .map_err(db_error)?;
                let extra = rows.len() > limit;
                rows.truncate(limit);
                if backwards {
                    rows.reverse();
                }
                let commits = if load_commits && !rows.is_empty() {
                    if let Some(repo) = repository(request, &self.project)? {
                        let shas = rows
                            .iter()
                            .map(|row| row.sha.clone())
                            .collect::<BTreeSet<_>>();
                        let shas: Vec<_> = shas.into_iter().collect();
                        Some(Arc::new(commit_metadata(&repo, &shas).await?))
                    } else {
                        None
                    }
                } else {
                    None
                };
                let mut page = Connection::new(
                    has_after || (backwards && extra),
                    has_before || (!backwards && extra),
                );
                for row in rows {
                    let cursor = OpaqueCursor(DeploymentCursor {
                        finished_at: by_finished.then(|| {
                            row.finished_at
                                .map(|time| time.format("%Y-%m-%d %H:%M:%S%.9f %z").to_string())
                        }),
                        id: row.id.to_string(),
                    });
                    let mut deployment = Deployment::new(&self.project, row)?;
                    deployment.commits = commits.clone();
                    page.edges.push(Edge::new(cursor, deployment));
                }
                Ok::<_, Error>(page)
            },
        )
        .await
        .map(Some)
    }

    async fn deployments_display_count(&self, ctx: &Context<'_>) -> Result<Option<String>> {
        let request = ctx.data::<ApiRequest>()?;
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM (SELECT FROM ci_deployment_details
             WHERE project_id=$1 AND environment_id=$2 LIMIT 1000) d",
        )
        .bind(self.project.id)
        .bind(self.number)
        .fetch_one(&request.app.db)
        .await
        .map_err(db_error)?;
        Ok(Some(if count >= 1000 {
            "999+".to_owned()
        } else {
            count.to_string()
        }))
    }

    async fn user_permissions(&self, ctx: &Context<'_>) -> Result<EnvironmentPermissions> {
        let request = ctx.data::<ApiRequest>()?;
        let writable = writable(request, &self.project).await?;
        let stop_environment = if writable {
            let role = Permission::from_role(&self.project.role).map_err(graphql_error)?;
            let repo = Repo::authorized(&request.app, request.actor.clone(), self.project.id, role)
                .map_err(graphql_error)?;
            environments::can_stop(&request.app, &repo, self.number, &self.state)
                .await
                .map_err(graphql_error)?
        } else {
            false
        };
        Ok(EnvironmentPermissions {
            update_environment: writable,
            destroy_environment: writable && self.state == "stopped",
            stop_environment,
        })
    }

    async fn deploy_freezes(&self) -> Option<Vec<CiFreezePeriod>> {
        Some(Vec::new())
    }
}

impl Deployment {
    fn new(project: &Project, row: Row) -> Result<Self> {
        let path = format!("/{}/{}", project.owner, project.name);
        let reference = utf8_percent_encode(&row.reference, REF_PATH_CHARS);
        Ok(Self {
            id: Some(ID(format!("gid://gitlab/Deployment/{}", row.id))),
            iid: Some(row.iid.to_string()),
            reference: Some(row.reference.clone()),
            ref_path: Some(format!("{path}/-/tree/{reference}")),
            tag: Some(row.tag),
            sha: Some(row.sha.clone()),
            created_at: Some(Time(row.created_at, SecondsFormat::Secs)),
            updated_at: Some(Time(row.updated_at, SecondsFormat::Secs)),
            finished_at: row.finished_at.map(|time| Time(time, SecondsFormat::Secs)),
            status: Some(DeploymentStatus::try_from(row.status.as_str())?),
            web_path: Some(format!(
                "{path}/-/environments/{}/deployments/{}",
                row.environment_id, row.iid
            )),
            project: project.clone(),
            row,
            commits: None,
        })
    }
}

fn repository(request: &ApiRequest, project: &Project) -> Result<Option<Repo>> {
    if !project.code_visible() {
        return Ok(None);
    }
    let permission = Permission::from_role(&project.role).map_err(graphql_error)?;
    let mut repo = Repo::authorized(&request.app, request.actor.clone(), project.id, permission)
        .map_err(graphql_error)?;
    let path = format!("{}/{}", project.owner, project.name);
    repo.project_url = Some(request.app.origin.join(&path).map_err(db_error)?);
    Ok(Some(repo))
}

async fn commit_metadata(repo: &Repo, shas: &[String]) -> Result<HashMap<String, Value>> {
    match refs::commits(repo, shas).await {
        Ok(commits) => Ok(commits),
        Err(error) if error.0 == StatusCode::NOT_FOUND => {
            let mut commits = HashMap::new();
            if shas.len() > 1 {
                for sha in shas {
                    match refs::commits(repo, std::slice::from_ref(sha)).await {
                        Ok(found) => commits.extend(found),
                        Err(error) if error.0 == StatusCode::NOT_FOUND => {}
                        Err(error) => return Err(graphql_error(error)),
                    }
                }
            }
            Ok(commits)
        }
        Err(error) => Err(graphql_error(error)),
    }
}

#[ComplexObject]
impl Deployment {
    async fn job(&self, ctx: &Context<'_>) -> Result<Option<CiJob>> {
        let Some(id) = self.row.job_id else {
            return Ok(None);
        };
        pipeline_needs::project_job(ctx, &self.project, JobId(id)).await
    }

    async fn commit(&self, ctx: &Context<'_>) -> Result<Option<Commit>> {
        let request = ctx.data::<ApiRequest>()?;
        let sha = &self.row.sha;
        let commits = match &self.commits {
            Some(commits) => commits.clone(),
            None => {
                let Some(repo) = repository(request, &self.project)? else {
                    return Ok(None);
                };
                Arc::new(commit_metadata(&repo, std::slice::from_ref(sha)).await?)
            }
        };
        let path = format!("/{}/{}", self.project.owner, self.project.name);
        let Some(mut commit) = commits
            .get(sha)
            .and_then(|row| Commit::from_metadata(sha, self.project.id, &path, row))
        else {
            return Ok(None);
        };
        if ctx.look_ahead().field("author").exists()
            && let Some(email) = &commit.author_email
        {
            commit.author = PipelineUser::by_commit_email(&request.app, email).await?;
        }
        Ok(Some(commit))
    }

    async fn tags(&self, ctx: &Context<'_>) -> Result<Option<Vec<DeploymentTag>>> {
        let request = ctx.data::<ApiRequest>()?;
        let Some(repo) = repository(request, &self.project)? else {
            return Ok(None);
        };
        let points_at = format!("--points-at={}", self.row.sha);
        let tags = repo
            .output(
                &[
                    "for-each-ref",
                    "--format=%(refname:strip=2)",
                    "--count=100",
                    &points_at,
                    "refs/tags",
                ],
                1024 * 1024,
            )
            .await
            .map_err(graphql_error)?
            .unwrap_or_default();
        Ok(Some(
            String::from_utf8_lossy(&tags)
                .lines()
                .map(|name| DeploymentTag {
                    name: Some(name.to_owned()),
                    path: Some(format!("tags/{name}")),
                    web_path: Some(format!(
                        "/{}/{}/-/tags/{}",
                        self.project.owner,
                        self.project.name,
                        utf8_percent_encode(name, REF_PATH_CHARS)
                    )),
                })
                .collect(),
        ))
    }

    async fn triggerer(&self, ctx: &Context<'_>) -> Result<Option<PipelineUser>> {
        let request = ctx.data::<ApiRequest>()?;
        let actor: Option<(i64, String, String)> = sqlx::query_as(
            "SELECT api_id,username,coalesce(display_name,username) FROM accounts WHERE username=$1",
        )
        .bind(&self.row.actor)
        .fetch_optional(&request.app.db)
        .await
        .map_err(db_error)?;
        Ok(actor
            .map(|(id, username, name)| PipelineUser::account(&request.app, id, username, name)))
    }

    async fn user_permissions(&self, ctx: &Context<'_>) -> Result<DeploymentPermissions> {
        let request = ctx.data::<ApiRequest>()?;
        let writable = writable(request, &self.project).await?;
        let role = Permission::from_role(&self.project.role).map_err(graphql_error)?;
        let mut can_update = writable;
        if writable && self.row.job_id.is_some() {
            let repo = Repo::authorized(&request.app, request.actor.clone(), self.project.id, role)
                .map_err(graphql_error)?;
            can_update =
                pipeline_create::ref_allowed(&repo, &self.row.reference, self.row.tag, role)
                    .await
                    .map_err(graphql_error)?;
        }
        Ok(DeploymentPermissions {
            update_deployment: can_update,
            destroy_deployment: writable && role >= Permission::Maintain,
        })
    }
}

async fn writable(request: &ApiRequest, project: &Project) -> Result<bool> {
    if request.actor.is_empty() || environments::permission(project, Permission::Write).is_err() {
        return Ok(false);
    }
    let mut db = request.app.db.acquire().await.map_err(db_error)?;
    lifecycle::is_writable(&mut db, project.id)
        .await
        .map_err(graphql_error)
}

fn db_error(error: impl std::fmt::Display) -> Error {
    graphql_error(internal(error))
}
