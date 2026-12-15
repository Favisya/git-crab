use super::{CLOSED_AT_PREFIX, lock_review, object, run_ref_transaction, webhook, write_marker};
use crate::{
    App,
    access::{WebResult, internal},
    projects::locked_git,
    repository::Repo,
    review_sources,
};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use uuid::Uuid;

pub(crate) async fn close(
    app: &App,
    db: &mut PgConnection,
    source: &Repo,
    actor: &str,
    branch: &str,
    receipt: Uuid,
    at: DateTime<Utc>,
) -> WebResult<()> {
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT r.project_id,r.id FROM reviews r LEFT JOIN review_sources s ON s.review_id=r.id
         WHERE r.created_at<=$3 AND r.source_branch=$2 AND r.imported_state IS NULL AND (
            (s.review_id IS NULL AND r.project_id=$1) OR
            (s.source_project_id=$1 AND NOT s.detached AND s.initial_sha IS NULL))
         ORDER BY r.project_id,r.id",
    )
    .bind(source.id)
    .bind(branch)
    .bind(at)
    .fetch_all(&mut *db)
    .await
    .map_err(internal)?;
    let reference = format!("refs/heads/{branch}");
    // The receipt in the closed marker lets a retried push finish its SQL transaction
    // after Git committed, without treating an unrelated manual closure as this action.
    let marker_data = format!("{CLOSED_AT_PREFIX}{}\npush:{receipt}", at.to_rfc3339());
    for (project, id) in rows {
        let target = Repo::for_import(
            project,
            app.repos.join(format!("{project}.git")),
            actor.to_owned(),
        );
        let review = match lock_review(db, project, id).await {
            Ok(review) => review,
            Err(error) if error.0 == StatusCode::NOT_FOUND => continue,
            Err(error) => return Err(error),
        };
        if review.detached || review.source_branch != branch {
            continue;
        }
        if !close_ref(source, &target, id, &reference, marker_data.as_bytes()).await? {
            continue;
        }
        let previous_updated_at: DateTime<Utc> =
            sqlx::query_scalar("SELECT updated_at FROM reviews WHERE id=$1")
                .bind(id)
                .fetch_one(&mut *db)
                .await
                .map_err(internal)?;
        sqlx::query(
            "UPDATE reviews SET updated_at=greatest(updated_at,clock_timestamp()) WHERE id=$1",
        )
        .bind(id)
        .execute(&mut *db)
        .await
        .map_err(internal)?;
        webhook::enqueue(
            app,
            db,
            &target,
            id,
            actor,
            webhook::Change::AutomaticClose {
                previous_updated_at,
            },
        )
        .await?;
    }
    Ok(())
}

async fn close_ref(
    source: &Repo,
    target: &Repo,
    id: Uuid,
    source_ref: &str,
    marker_data: &[u8],
) -> WebResult<bool> {
    let closed = format!("refs/forge/closed/{id}");
    let merged = format!("refs/forge/merged/{id}/head");
    if let Some(marker) = object(target, &closed).await? {
        let raw = target.output(&["cat-file", "blob", &marker], 160).await?;
        return Ok(raw.as_deref() == Some(marker_data));
    }
    if object(target, &merged).await?.is_some() || object(source, source_ref).await?.is_some() {
        return Ok(false);
    }
    let mut command = locked_git(&target.path);
    let verify_source = if source.id == target.id {
        format!("verify {source_ref}\n")
    } else {
        match review_sources::guard_refs(&source.path, &[(source_ref, None)]).await {
            Ok(guard) => review_sources::inherit_guard(&mut command, guard),
            Err(error)
                if error.0 == StatusCode::CONFLICT
                    && object(source, source_ref).await?.is_some() =>
            {
                return Ok(false);
            }
            Err(error) => return Err(error),
        }
        String::new()
    };
    let marker = write_marker(target, marker_data).await?;
    let transaction = format!(
        "start\nverify {merged}\n{verify_source}create {closed} {marker}\nprepare\ncommit\n"
    );
    if run_ref_transaction(target, &transaction, command).await? {
        return Ok(true);
    }
    if let Some(found) = object(target, &closed).await? {
        return Ok(found == marker);
    }
    if object(target, &merged).await?.is_some() || object(source, source_ref).await?.is_some() {
        return Ok(false);
    }
    Err(internal(
        "could not close merge request after source deletion",
    ))
}
