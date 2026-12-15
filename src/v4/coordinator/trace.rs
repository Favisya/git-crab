use super::*;
use crate::{
    access::identify_v4,
    v4::{READABLE_PROJECTS, ci_visibility, find_from_connection},
};
use axum::{
    body::Bytes,
    extract::Query,
    http::{HeaderMap, header},
};

// GitLab CE's default `ci_jobs_trace_size_limit` is 100 MiB, exclusive.
const MAX_TRACE: usize = 100 * 1024 * 1024;

fn debug_flag(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "true" | "t" | "yes" | "y" | "1" | "on"
    )
}

pub(super) fn debug_enabled(variables: &[Value]) -> bool {
    ["CI_DEBUG_TRACE", "CI_DEBUG_SERVICES"]
        .into_iter()
        .any(|key| {
            variables
                .iter()
                .rev()
                .find(|variable| variable["key"].as_str() == Some(key))
                .and_then(|variable| variable["value"].as_str())
                .is_some_and(debug_flag)
        })
}

#[test]
fn debug_trace_uses_the_effective_variable_values() {
    assert!(!debug_enabled(&[]));
    let variables = [
        json!({"key":"CI_DEBUG_TRACE","value":"true"}),
        json!({"key":"CI_DEBUG_TRACE","value":"false"}),
        json!({"key":"CI_DEBUG_SERVICES","value":"On"}),
    ];
    assert!(!debug_enabled(&variables[..2]));
    assert!(debug_enabled(&variables));
}

pub(super) async fn matches(db: &mut PgConnection, id: i64, info: TraceInfo) -> WebResult<bool> {
    let trace: Vec<u8> = sqlx::query_scalar("SELECT trace FROM ci_jobs WHERE id=$1")
        .bind(id)
        .fetch_one(db)
        .await
        .map_err(internal)?;
    Ok(info.bytesize.is_none_or(|n| n == trace.len() as i64)
        && info
            .checksum
            .is_none_or(|c| c == format!("crc32:{:08x}", crc32fast::hash(&trace))))
}

pub(in crate::v4) async fn mark_watched(
    db: &sqlx::PgPool,
    project: uuid::Uuid,
    job: i64,
) -> WebResult<()> {
    sqlx::query(
        "UPDATE ci_jobs j SET trace_watched_until=clock_timestamp()+interval '10 seconds'
         FROM ci_pipelines p WHERE p.id=j.pipeline_id AND p.project_id=$1 AND j.id=$2 AND j.status='running'",
    )
    .bind(project)
    .bind(job)
    .execute(db)
    .await
    .map_err(internal)?;
    Ok(())
}

async fn drop_trace_limit(app: &App, id: i64, digest: &[u8]) -> WebResult<Response> {
    let mut tx = app.db.begin().await.map_err(internal)?;
    // Completing a job locks the pipeline before the job. Normal trace appends never acquire that pipeline lock.
    let pipeline: i64 = sqlx::query_scalar(
        "SELECT c.id FROM ci_pipelines c JOIN ci_jobs j ON j.pipeline_id=c.id
         WHERE j.id=$1 AND j.job_token_digest=$2
         AND j.status IN ('running','canceling')
         AND j.deadline_at>now()-make_interval(secs=>$3::integer) FOR UPDATE OF c",
    )
    .bind(id)
    .bind(digest)
    .bind(FINAL_UPDATE_GRACE_SECONDS)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(denied)?;
    let changed = sqlx::query(
        "UPDATE ci_jobs SET status=CASE WHEN status='canceling' THEN 'canceled' ELSE 'failed' END,
           failure_reason=CASE WHEN status='canceling' THEN NULL ELSE 'trace_size_exceeded' END,
           finished_at=clock_timestamp()
         WHERE id=$1 AND job_token_digest=$2
           AND status IN ('running','canceling') AND deadline_at>now()-make_interval(secs=>$3::integer)",
    )
    .bind(id)
    .bind(digest)
    .bind(FINAL_UPDATE_GRACE_SECONDS)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    if changed.rows_affected() != 1 {
        return Err(denied());
    }
    crate::ci::advance(&mut tx, pipeline)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok((
        StatusCode::FORBIDDEN,
        Json(json!({"message":"403 Forbidden"})),
    )
        .into_response())
}

#[derive(Deserialize)]
pub(super) struct TraceOptions {
    debug_trace: Option<String>,
}

pub(super) async fn append(
    State(app): State<App>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    Path(id): Path<i64>,
    Query(options): Query<TraceOptions>,
    headers: HeaderMap,
    body: Bytes,
) -> WebResult<Response> {
    let token = headers
        .get("job-token")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(denied)?;
    let offset = headers
        .get(header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|r| r.split_once('-'))
        .and_then(|(start, _)| start.parse::<usize>().ok())
        .ok_or_else(|| bad_request("Invalid Content-Range"))?;
    let digest = Sha256::digest(token.as_bytes());
    runners::heartbeat_job(&app.db, id, digest.as_slice(), peer.ip()).await?;
    // Count the submitted bytes rather than the client's reported end.
    let end = offset
        .checked_add(body.len())
        .ok_or_else(|| bad_request("Invalid trace length"))?;
    if end >= MAX_TRACE {
        return drop_trace_limit(&app, id, digest.as_slice()).await;
    }
    let mut db = app.db.begin().await.map_err(internal)?;
    let (size, status, watched): (i32, String, bool) = sqlx::query_as(
        "SELECT octet_length(j.trace),j.status,
        coalesce(j.trace_watched_until>clock_timestamp(),false) FROM ci_jobs j
        WHERE j.id=$1 AND j.job_token_digest=$2 AND j.status IN ('running','canceling')
          AND j.deadline_at>now()-make_interval(secs=>$3::integer) FOR UPDATE OF j",
    )
    .bind(id)
    .bind(digest.as_slice())
    .bind(FINAL_UPDATE_GRACE_SECONDS)
    .fetch_optional(&mut *db)
    .await
    .map_err(internal)?
    .ok_or_else(denied)?;
    let size = size as usize;
    // A replay ending at the stored cursor is acknowledged without replacing any bytes.
    if offset != size && end != size {
        return Ok((
            StatusCode::RANGE_NOT_SATISFIABLE,
            [("Range", format!("0-{size}"))],
        )
            .into_response());
    }
    let debug = offset == 0 && options.debug_trace.as_deref().is_some_and(debug_flag);
    if offset == size && (!body.is_empty() || debug) {
        sqlx::query(
            "UPDATE ci_jobs SET trace=trace||$2::bytea,
                     debug_trace_enabled=debug_trace_enabled OR $3 WHERE id=$1",
        )
        .bind(id)
        .bind(body.as_ref())
        .bind(debug)
        .execute(&mut *db)
        .await
        .map_err(internal)?;
    }
    db.commit().await.map_err(internal)?;
    Ok((
        StatusCode::ACCEPTED,
        [
            ("Range", format!("0-{end}")),
            ("Job-Status", status),
            (
                "X-GitLab-Trace-Update-Interval",
                if watched { "3" } else { "60" }.to_owned(),
            ),
        ],
    )
        .into_response())
}

pub(super) async fn read(
    State(app): State<App>,
    Path((project, id)): Path<(String, i64)>,
    headers: HeaderMap,
) -> WebResult<Response> {
    let (bytes, _) = visible_trace(&app, &headers, &project, id, None).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    )
        .into_response())
}

pub(in crate::v4) async fn visible_trace(
    app: &App,
    headers: &HeaderMap,
    project: &str,
    id: i64,
    tail: Option<i32>,
) -> WebResult<(Vec<u8>, usize)> {
    let actor = identify_v4(&app.db, &headers).await?;
    let mut tx = issues::snapshot(&app.db).await?;
    let project = find_from_connection(&mut *tx, &actor, &project, READABLE_PROJECTS).await?;
    let level = project.direct_level.max(project.group_level);
    let settings = ci_visibility::stored(&mut *tx, &project).await?;
    if level.is_none() && (project.visibility != "public" || settings.is_none()) {
        return Err(missing());
    }
    if settings.is_some_and(|settings| !settings.permits(&project.visibility, level)) {
        return Err(issues::forbidden());
    }
    let (bytes, total): (Option<Vec<u8>>, i32) = sqlx::query_as(
        "SELECT CASE WHEN j.debug_trace_enabled AND NOT $5 THEN NULL
             WHEN $4::integer IS NULL THEN j.trace ELSE
             substring(j.trace FROM greatest(octet_length(j.trace) - $4 + 1, 1) FOR $4)
         END, octet_length(j.trace)
         FROM ci_jobs j JOIN ci_pipelines c ON c.id=j.pipeline_id
         WHERE c.project_id=$1 AND j.id=$2 AND ($3 OR j.status IN ('success','failed'))",
    )
    .bind(project.id)
    .bind(id)
    .bind(level.is_some())
    .bind(tail)
    .bind(level.is_some_and(|level| level >= i32::from(crate::access::Permission::Write.level())))
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    tx.commit().await.map_err(internal)?;
    let bytes = bytes.ok_or(WebError(
        StatusCode::FORBIDDEN,
        "You must have Developer or higher permissions to view a job log with debug trace enabled",
    ))?;
    Ok((bytes, total as usize))
}
