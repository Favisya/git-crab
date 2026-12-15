use super::{
    bad_request, ci_jobs, input::NestedInput, job_variables, pipeline_cancel, pipeline_variables,
};
use crate::{
    App,
    access::{WebError, WebResult, internal, missing},
    ci::job_inputs,
};
use axum::{
    Json,
    extract::{FromRequest, Path, Request, State},
    http::{HeaderMap, StatusCode, header},
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Options {
    #[serde(default)]
    job_variables_attributes: Vec<job_variables::Input>,
    #[serde(default)]
    job_inputs: job_inputs::Values,
}

pub(super) async fn play(
    State(app): State<App>,
    Path((project, id)): Path<(String, i64)>,
    headers: HeaderMap,
    request: Request,
) -> Result<Json<Value>, job_inputs::SetError> {
    let options = options(&app, &headers, request).await?;
    let variables = options
        .job_variables_attributes
        .into_iter()
        .map(Into::into)
        .collect();
    play_for(
        &app,
        &project,
        id,
        &headers,
        variables,
        job_inputs::Overrides::rest(options.job_inputs),
    )
    .await?;
    Ok(ci_jobs::one(&app, &project, id, &headers, true).await?)
}

async fn options(app: &App, headers: &HeaderMap, request: Request) -> WebResult<Options> {
    if request.uri().query().is_some_and(|query| !query.is_empty()) {
        return Err(bad_request("Unsupported manual job query parameters"));
    }
    if headers.contains_key(header::CONTENT_TYPE)
        && !headers
            .get(header::CONTENT_LENGTH)
            .is_some_and(|n| n == "0")
    {
        let NestedInput(options) = NestedInput::<Options>::from_request(request, app)
            .await
            .map_err(|_| bad_request("Invalid manual job parameters"))?;
        return Ok(options);
    }
    Ok(Options::default())
}

pub(super) async fn play_for(
    app: &App,
    project: &str,
    id: i64,
    headers: &HeaderMap,
    mut variables: Vec<pipeline_variables::Input>,
    inputs: job_inputs::Overrides,
) -> Result<uuid::Uuid, job_inputs::SetError> {
    let mut locked = pipeline_cancel::lock(
        app,
        project,
        headers,
        pipeline_cancel::Target::PlayJob(id),
        false,
    )
    .await?;
    job_variables::validate(&mut locked, id, &mut variables).await?;
    let _target_policy = crate::ci::children::manual_bridge_access(
        app,
        &mut locked.tx,
        locked.project,
        locked.pipeline,
        id,
        &locked.actor,
    )
    .await?;
    if !enqueue(&mut locked.tx, locked.pipeline, id, &locked.actor)
        .await
        .map_err(internal)?
    {
        return Err(bad_request("Unplayable job").into());
    }
    job_variables::save(
        app,
        &mut locked.tx,
        locked.project,
        id,
        job_variables::values(variables),
    )
    .await?;
    job_inputs::set(app, &mut locked.tx, locked.project, id, inputs).await?;
    crate::ci::advance(&mut locked.tx, locked.pipeline)
        .await
        .map_err(internal)?;
    locked.tx.commit().await.map_err(internal)?;
    Ok(locked.project)
}

pub(super) async fn enqueue(
    db: &mut sqlx::PgConnection,
    pipeline: i64,
    id: i64,
    actor: &str,
) -> sqlx::Result<bool> {
    let updated = sqlx::query(
        "UPDATE ci_jobs SET status='pending',pending_at=clock_timestamp(),scheduled_at=NULL,
            scheduled_retry_at=NULL,scheduled_denials=0,retry_actor=$3
         WHERE id=$1 AND pipeline_id=$2 AND status IN ('manual','scheduled') AND NOT retried
           AND downstream_pipeline_id IS NULL",
    )
    .bind(id)
    .bind(pipeline)
    .bind(actor)
    .execute(&mut *db)
    .await?;
    if updated.rows_affected() != 1 {
        return Ok(false);
    }
    crate::ci::needs::resume_dependents(db, pipeline, id).await?;
    Ok(true)
}

pub(super) async fn unschedule(
    app: &App,
    project: &str,
    id: i64,
    headers: &HeaderMap,
) -> WebResult<uuid::Uuid> {
    let mut locked = pipeline_cancel::lock(
        app,
        project,
        headers,
        pipeline_cancel::Target::Job(id),
        false,
    )
    .await?;
    let changed = sqlx::query(
        "UPDATE ci_jobs SET status='manual',scheduled_at=NULL,scheduled_retry_at=NULL,scheduled_denials=0
         WHERE id=$1 AND pipeline_id=$2 AND status='scheduled' AND NOT retried",
    )
    .bind(id)
    .bind(locked.pipeline)
    .execute(&mut *locked.tx)
    .await
    .map_err(internal)?;
    if changed.rows_affected() != 1 {
        return Err(WebError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Unprocessable entity",
        ));
    }
    crate::ci::advance(&mut locked.tx, locked.pipeline)
        .await
        .map_err(internal)?;
    locked.tx.commit().await.map_err(internal)?;
    Ok(locked.project)
}

pub(crate) async fn unschedule_web(
    State(app): State<App>,
    Path((owner, project, id)): Path<(String, String, i64)>,
    headers: HeaderMap,
) -> WebResult<(StatusCode, [(header::HeaderName, String); 1])> {
    let project = format!("{owner}/{project}");
    unschedule(&app, &project, id, &headers).await?;
    Ok((
        StatusCode::FOUND,
        [(header::LOCATION, format!("/{project}/-/jobs/{id}"))],
    ))
}

pub(crate) async fn play_web(
    State(app): State<App>,
    Path((owner, project, id)): Path<(String, String, i64)>,
    headers: HeaderMap,
    request: Request,
) -> WebResult<(StatusCode, [(header::HeaderName, String); 1])> {
    let options = options(&app, &headers, request).await?;
    let variables = options
        .job_variables_attributes
        .into_iter()
        .map(Into::into)
        .collect();
    let project = format!("{owner}/{project}");
    play_for(
        &app,
        &project,
        id,
        &headers,
        variables,
        job_inputs::Overrides::rest(options.job_inputs),
    )
    .await?;
    Ok((
        StatusCode::FOUND,
        [(header::LOCATION, format!("/{project}/-/jobs/{id}"))],
    ))
}

pub(crate) async fn play_stage_web(
    State(app): State<App>,
    Path((owner, project, pipeline, stage)): Path<(String, String, i64, String)>,
    headers: HeaderMap,
) -> WebResult<StatusCode> {
    let path = format!("{owner}/{project}");
    let mut locked = pipeline_cancel::lock(
        &app,
        &path,
        &headers,
        pipeline_cancel::Target::Pipeline(pipeline),
        false,
    )
    .await
    .map_err(|error| {
        if error.0 == StatusCode::FORBIDDEN {
            missing()
        } else {
            error
        }
    })?;
    let jobs: Vec<(i64, bool, bool)> = sqlx::query_as(
        "SELECT id,status='manual' AND downstream_pipeline_id IS NULL
                   AND NOT ci_job_has_outdated_deployment(id),bridge_includes IS NOT NULL
         FROM ci_jobs WHERE pipeline_id=$1 AND NOT retried AND stage=$2 ORDER BY id",
    )
    .bind(locked.pipeline)
    .bind(stage)
    .fetch_all(&mut *locked.tx)
    .await
    .map_err(internal)?;
    if jobs.is_empty() {
        return Err(missing());
    }
    let mut policies = Vec::new();
    let mut played = false;
    for (job, playable, bridge) in jobs {
        if !playable {
            continue;
        }
        if bridge {
            match crate::ci::children::manual_bridge_access(
                &app,
                &mut locked.tx,
                locked.project,
                locked.pipeline,
                job,
                &locked.actor,
            )
            .await
            {
                Ok(Some(policy)) => policies.push(policy),
                Ok(None) => {}
                Err(error) if error.0 == StatusCode::FORBIDDEN => continue,
                Err(error) => return Err(error),
            }
        }
        played |= enqueue(&mut locked.tx, locked.pipeline, job, &locked.actor)
            .await
            .map_err(internal)?;
    }
    if played {
        crate::ci::advance(&mut locked.tx, locked.pipeline)
            .await
            .map_err(internal)?;
    }
    locked.tx.commit().await.map_err(internal)?;
    drop(policies);
    Ok(StatusCode::NO_CONTENT)
}
