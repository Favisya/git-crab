use super::{
    ApiRequest, CiJob, CiJobArtifact, CiJobArtifactConnection, CiJobConnection, GraphJob,
    JobPresentation, Pipeline, Project, Time, graphql_error, internal, pipeline_job_project,
};
use crate::{
    access::{Permission, authenticated_v4, lock_token, missing},
    v4::{ci_visibility, find, issues},
};
use async_graphql::{
    Context, Enum, Error, ID, InputObject, InputValueError, InputValueResult, Result, Scalar,
    ScalarType, SimpleObject, Value, connection::PageInfo,
};
use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use std::{collections::BTreeSet, sync::Arc};
use uuid::Uuid;

const ID_PREFIX: &str = "gid://gitlab/Ci::JobArtifact/forge-";
const ARTIFACT_LIMIT: usize = 100;
const ID_STRIDE: u128 = 8;

#[derive(Clone, Copy, Enum, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum JobArtifactFileType {
    Archive = 0,
    Junit = 1,
    Dotenv = 2,
    #[graphql(name = "CODEQUALITY")]
    CodeQuality = 3,
}

impl JobArtifactFileType {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "archive" => Some(Self::Archive),
            "junit" => Some(Self::Junit),
            "dotenv" => Some(Self::Dotenv),
            "codequality" => Some(Self::CodeQuality),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Archive => "archive",
            Self::Junit => "junit",
            Self::Dotenv => "dotenv",
            Self::CodeQuality => "codequality",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ArtifactId {
    job: i64,
    kind: u8,
}

impl ArtifactId {
    fn new(job: i64, kind: JobArtifactFileType) -> Self {
        Self {
            job,
            kind: kind as u8,
        }
    }

    fn kind(self) -> JobArtifactFileType {
        match self.kind {
            0 => JobArtifactFileType::Archive,
            1 => JobArtifactFileType::Junit,
            2 => JobArtifactFileType::Dotenv,
            _ => JobArtifactFileType::CodeQuality,
        }
    }

    fn global(self) -> String {
        let id = (self.job as u128) * ID_STRIDE + u128::from(self.kind);
        format!("{ID_PREFIX}{id}")
    }
}

pub(super) fn artifact_id(job: i64, kind: JobArtifactFileType) -> ID {
    ID(ArtifactId::new(job, kind).global())
}

#[Scalar(name = "CiJobArtifactID")]
impl ScalarType for ArtifactId {
    fn parse(value: Value) -> InputValueResult<Self> {
        let Value::String(value) = value else {
            return Err(InputValueError::expected_type(value));
        };
        let invalid = || InputValueError::custom("Invalid job artifact global ID");
        let value: u128 = value
            .strip_prefix(ID_PREFIX)
            .and_then(|id| id.parse().ok())
            .ok_or_else(invalid)?;
        let job = i64::try_from(value / ID_STRIDE).map_err(|_| invalid())?;
        let kind = (value % ID_STRIDE) as u8;
        if job <= 0 || kind > 3 {
            return Err(invalid());
        }
        Ok(Self { job, kind })
    }

    fn to_value(&self) -> Value {
        Value::String(self.global())
    }
}

pub(super) struct Inventory {
    pub pipeline: Pipeline,
    pub reference: String,
    pub reference_path: String,
    pub sha: String,
    pub commit_path: String,
    pub finished_at: Option<Time>,
    pub archive_path: Option<String>,
    pub files: Vec<CiJobArtifact>,
}

#[derive(sqlx::FromRow)]
struct JobRow {
    #[sqlx(flatten)]
    job: GraphJob,
    pipeline: i64,
    iid: i64,
    pipeline_status: String,
    source: String,
    reference: String,
    sha: String,
    finished_at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct FileRow {
    file_type: String,
    filename: String,
    size: i64,
    expires_at: Option<DateTime<Utc>>,
}

pub(in crate::v4::graphql) async fn jobs(
    ctx: &Context<'_>,
    project: &Project,
    with_artifacts: Option<bool>,
    first: Option<i32>,
    last: Option<i32>,
    after: Option<String>,
    before: Option<String>,
) -> Result<Option<CiJobConnection>> {
    let request = ctx.data::<ApiRequest>()?;
    let path = format!("{}/{}", project.owner, project.name);
    let Some(project) = pipeline_job_project(request, &path).await? else {
        return Ok(None);
    };
    let permission = Permission::from_role(&project.role).map_err(graphql_error)?;
    let access = i16::from(permission.level());
    let is_backward = last.is_some() && first.is_none();
    let limit = first.or(last).unwrap_or(20).clamp(1, 100) as usize;
    let after = cursor_number(after.as_deref())?;
    let before = cursor_number(before.as_deref())?;
    let mut tx = issues::snapshot(&request.app.db)
        .await
        .map_err(graphql_error)?;
    // Recheck the project grant in the same snapshot used for rows and artifact metadata.
    let project = crate::v4::find_from_connection(
        &mut *tx,
        &request.actor,
        &path,
        crate::v4::READABLE_PROJECTS,
    )
    .await
    .map_err(graphql_error)?;
    ci_visibility::existing_reader(&mut *tx, &project)
        .await
        .map_err(graphql_error)?;
    let access = access.min(i16::from(
        Permission::from_role(&project.role)
            .map_err(graphql_error)?
            .level(),
    ));
    if access < i16::from(Permission::Read.level()) {
        return Ok(None);
    }
    let order = if is_backward { "ASC" } else { "DESC" };
    let mut rows: Vec<JobRow> = sqlx::query_as(&format!(
        "SELECT j.id,j.name,j.stage,j.stage_index,j.status,j.allow_failure,j.failure_reason,
            j.needs,j.scheduled_at,j.created_at,j.started_at,j.manual_job,j.retried,
            ci_job_has_outdated_deployment(j.id) AS outdated_deployment,
            false AS is_bridge,false AS linked,NULL::text AS downstream_path,
            c.id AS pipeline,c.iid,c.status AS pipeline_status,c.source,
            coalesce(c.merge_request_ref,c.branch) AS reference,c.sha,j.finished_at
         FROM ci_jobs j JOIN ci_pipelines c ON c.id=j.pipeline_id
         WHERE c.project_id=$1 AND j.bridge_includes IS NULL AND j.artifact_access<=$2
           AND ($3::bigint IS NULL OR j.id<$3) AND ($4::bigint IS NULL OR j.id>$4)
           AND ($6::boolean IS NULL OR $6=(
                EXISTS(SELECT FROM ci_job_artifacts a WHERE a.job_id=j.id)
                OR EXISTS(SELECT FROM ci_job_dotenv_reports d WHERE d.job_id=j.id)))
         ORDER BY j.id {order} LIMIT $5",
    ))
    .bind(project.id)
    .bind(access)
    .bind(after)
    .bind(before)
    .bind(limit as i64 + 1)
    .bind(with_artifacts)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)
    .map_err(graphql_error)?;
    let more = rows.len() > limit;
    rows.truncate(limit);
    if is_backward {
        rows.reverse();
    }
    let path = format!("/{path}");
    let mut nodes = Vec::with_capacity(rows.len());
    for row in rows {
        let job_path = format!("{path}/-/jobs/{}", row.job.id);
        let files = files(&mut tx, row.job.id, &job_path)
            .await
            .map_err(graphql_error)?;
        let archive_path = files
            .iter()
            .any(|file| file.file_type == JobArtifactFileType::Archive)
            .then(|| format!("{job_path}/artifacts/browse"));
        let mut pipeline = Pipeline::new(row.pipeline, &row.pipeline_status, &path);
        pipeline.iid = Some(row.iid.to_string());
        let presentation = Arc::new(JobPresentation {
            path: path.clone(),
            source: row.source,
            can_manage: false,
        });
        let mut job = CiJob::new(row.job, presentation);
        let reference = percent_encoding::utf8_percent_encode(
            &row.reference,
            percent_encoding::NON_ALPHANUMERIC,
        );
        job.inventory = Some(Inventory {
            pipeline,
            reference_path: format!("{path}/-/commits/{reference}"),
            commit_path: format!("{path}/-/commit/{}", row.sha),
            reference: row.reference,
            sha: row.sha,
            finished_at: row.finished_at.map(Time::millis),
            archive_path,
            files,
        });
        nodes.push(job);
    }
    tx.commit().await.map_err(internal).map_err(graphql_error)?;
    let page_info = PageInfo {
        has_next_page: if is_backward { before.is_some() } else { more },
        has_previous_page: if is_backward { more } else { after.is_some() },
        start_cursor: nodes.first().map(|job| job.number.to_string()),
        end_cursor: nodes.last().map(|job| job.number.to_string()),
    };
    Ok(Some(CiJobConnection {
        nodes,
        page_info: Some(page_info),
    }))
}

fn cursor_number(value: Option<&str>) -> Result<Option<i64>> {
    value
        .filter(|cursor| !cursor.is_empty())
        .map(|cursor| {
            cursor
                .parse::<i64>()
                .ok()
                .filter(|id| *id > 0)
                .ok_or_else(|| Error::new("Invalid job cursor"))
        })
        .transpose()
}

async fn files(
    db: &mut PgConnection,
    job: i64,
    path: &str,
) -> crate::access::WebResult<Vec<CiJobArtifact>> {
    let rows: Vec<FileRow> = sqlx::query_as(
        "SELECT file_type,filename,octet_length(data)::bigint AS size,expires_at
         FROM ci_job_artifacts WHERE job_id=$1
         UNION ALL SELECT 'dotenv',filename,size,expires_at FROM ci_job_dotenv_reports WHERE job_id=$1
         ORDER BY file_type",
    )
    .bind(job)
    .fetch_all(db)
    .await
    .map_err(internal)?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let kind = JobArtifactFileType::from_name(&row.file_type)?;
            Some(CiJobArtifact {
                id: ID(ArtifactId::new(job, kind).global()),
                download_path: format!("{path}/artifacts/download?file_type={}", kind.name()),
                file_type: kind,
                name: Some(row.filename),
                size: row.size,
                expire_at: row.expires_at.map(Time::millis),
            })
        })
        .collect())
}

pub(super) fn artifacts(inventory: &Inventory) -> CiJobArtifactConnection {
    CiJobArtifactConnection {
        nodes: inventory.files.clone(),
    }
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct BulkDestroyJobArtifactsInput {
    project_id: super::super::project_id::ProjectId,
    ids: Vec<ArtifactId>,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct BulkDestroyJobArtifactsPayload {
    destroyed_count: Option<usize>,
    destroyed_ids: Option<Vec<ArtifactId>>,
    errors: Vec<String>,
    client_mutation_id: Option<String>,
}

pub(in crate::v4::graphql) async fn bulk(
    ctx: &Context<'_>,
    input: BulkDestroyJobArtifactsInput,
) -> Result<BulkDestroyJobArtifactsPayload> {
    let request = ctx.data::<ApiRequest>()?;
    let project = input.project_id.number().to_string();
    let mut payload = BulkDestroyJobArtifactsPayload {
        destroyed_count: None,
        destroyed_ids: None,
        errors: Vec::new(),
        client_mutation_id: input.client_mutation_id,
    };
    if input.ids.is_empty() || input.ids.len() > ARTIFACT_LIMIT {
        payload
            .errors
            .push("Select between one and 100 job artifacts".into());
        return Ok(payload);
    }
    match remove(request, &project, &input.ids).await {
        Ok(true) => {
            payload.destroyed_count = Some(input.ids.len());
            payload.destroyed_ids = Some(input.ids);
        }
        Ok(false) => payload
            .errors
            .push("One or more selected artifacts are unavailable".into()),
        Err(error) => return Err(graphql_error(error)),
    }
    Ok(payload)
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct ArtifactDestroyInput {
    id: ArtifactId,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct ArtifactDestroyPayload {
    artifact: Option<CiJobArtifact>,
    errors: Vec<String>,
    client_mutation_id: Option<String>,
}

pub(in crate::v4::graphql) async fn single(
    ctx: &Context<'_>,
    input: ArtifactDestroyInput,
) -> Result<ArtifactDestroyPayload> {
    let request = ctx.data::<ApiRequest>()?;
    let project = project_for_job(request, input.id.job).await?;
    let deleted = remove(request, &project, &[input.id])
        .await
        .map_err(graphql_error)?;
    Ok(ArtifactDestroyPayload {
        artifact: None,
        errors: (!deleted)
            .then(|| "Selected artifact is unavailable".into())
            .into_iter()
            .collect(),
        client_mutation_id: input.client_mutation_id,
    })
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct JobArtifactsDestroyInput {
    id: ID,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct JobArtifactsDestroyPayload {
    destroyed_artifacts_count: usize,
    job: Option<CiJob>,
    errors: Vec<String>,
    client_mutation_id: Option<String>,
}

pub(in crate::v4::graphql) async fn job_artifacts(
    ctx: &Context<'_>,
    input: JobArtifactsDestroyInput,
) -> Result<JobArtifactsDestroyPayload> {
    let request = ctx.data::<ApiRequest>()?;
    let id = input
        .id
        .as_str()
        .strip_prefix("gid://gitlab/Ci::Build/")
        .and_then(|id| id.parse().ok())
        .filter(|id: &i64| *id > 0)
        .ok_or_else(|| Error::new("Invalid job global ID"))?;
    let project = project_for_job(request, id).await?;
    let (mut tx, project_id) = deletion(request, &project).await.map_err(graphql_error)?;
    let changed = delete_job_files(&mut tx, project_id, id)
        .await
        .map_err(graphql_error)?;
    tx.commit().await.map_err(internal).map_err(graphql_error)?;
    Ok(JobArtifactsDestroyPayload {
        destroyed_artifacts_count: changed,
        job: None,
        errors: Vec::new(),
        client_mutation_id: input.client_mutation_id,
    })
}

async fn project_for_job(request: &ApiRequest, job: i64) -> Result<String> {
    let project: i64 = sqlx::query_scalar(
        "SELECT p.api_id FROM ci_jobs j JOIN ci_pipelines c ON c.id=j.pipeline_id
         JOIN projects p ON p.id=c.project_id WHERE j.id=$1",
    )
    .bind(job)
    .fetch_optional(&request.app.db)
    .await
    .map_err(internal)
    .map_err(graphql_error)?
    .ok_or_else(|| graphql_error(missing()))?;
    Ok(project.to_string())
}

async fn deletion(
    request: &ApiRequest,
    key: &str,
) -> crate::access::WebResult<(sqlx::Transaction<'static, sqlx::Postgres>, Uuid)> {
    let (actor, token) = authenticated_v4(&request.app.db, &request.headers).await?;
    let project = find(&request.app, &actor, key).await?;
    let permission = Permission::from_role(&project.role)?;
    if permission < Permission::Maintain {
        return Err(issues::forbidden());
    }
    let mut tx = request.app.db.begin().await.map_err(internal)?;
    let permission =
        crate::push_access::lock_membership(&mut tx, project.id, &actor, permission).await?;
    lock_token(&mut tx, &actor, &token).await?;
    if permission < Permission::Maintain {
        return Err(issues::forbidden());
    }
    ci_visibility::existing_reader(&mut *tx, &project).await?;
    let active: bool = sqlx::query_scalar(
        "SELECT NOT archived AND deletion_marked_at IS NULL AND NOT forge_group_pending_deletion(namespace_id) FROM projects WHERE id=$1 FOR SHARE",
    )
    .bind(project.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if !active {
        return Err(issues::forbidden());
    }
    Ok((tx, project.id))
}

async fn remove(
    request: &ApiRequest,
    project: &str,
    ids: &[ArtifactId],
) -> crate::access::WebResult<bool> {
    let (mut tx, project) = deletion(request, project).await?;
    let jobs: Vec<i64> = ids
        .iter()
        .map(|id| id.job)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let locked: Vec<i64> = sqlx::query_scalar(
        "SELECT j.id FROM ci_jobs j JOIN ci_pipelines p ON p.id=j.pipeline_id
         WHERE p.project_id=$1 AND j.id=ANY($2) ORDER BY j.id FOR UPDATE OF j",
    )
    .bind(project)
    .bind(&jobs)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    if locked != jobs || ids.iter().copied().collect::<BTreeSet<_>>().len() != ids.len() {
        return Ok(false);
    }
    for id in ids {
        let kind = id.kind();
        let changed = if kind == JobArtifactFileType::Dotenv {
            sqlx::query("DELETE FROM ci_job_dotenv_reports WHERE job_id=$1")
                .bind(id.job)
                .execute(&mut *tx)
                .await
                .map_err(internal)?
        } else {
            sqlx::query("DELETE FROM ci_job_artifacts WHERE job_id=$1 AND file_type=$2")
                .bind(id.job)
                .bind(kind.name())
                .execute(&mut *tx)
                .await
                .map_err(internal)?
        };
        if changed.rows_affected() != 1 {
            return Ok(false);
        }
        if kind == JobArtifactFileType::Archive {
            sqlx::query("UPDATE ci_jobs SET artifacts_expire_at=NULL WHERE id=$1")
                .bind(id.job)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
    }
    tx.commit().await.map_err(internal)?;
    Ok(true)
}

async fn delete_job_files(
    db: &mut PgConnection,
    project: Uuid,
    job: i64,
) -> crate::access::WebResult<usize> {
    sqlx::query_scalar::<_, i64>(
        "SELECT j.id FROM ci_jobs j JOIN ci_pipelines p ON p.id=j.pipeline_id
         WHERE j.id=$1 AND p.project_id=$2 FOR UPDATE OF j",
    )
    .bind(job)
    .bind(project)
    .fetch_optional(&mut *db)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    let changed: i64 = sqlx::query_scalar(
        "WITH archives AS (DELETE FROM ci_job_artifacts WHERE job_id=$1 RETURNING job_id),
         dotenv AS (DELETE FROM ci_job_dotenv_reports WHERE job_id=$1 RETURNING job_id),
         clear_expiry AS (UPDATE ci_jobs SET artifacts_expire_at=NULL WHERE id=$1)
         SELECT (SELECT count(*) FROM archives)+(SELECT count(*) FROM dotenv)",
    )
    .bind(job)
    .fetch_one(db)
    .await
    .map_err(internal)?;
    Ok(changed as usize)
}
