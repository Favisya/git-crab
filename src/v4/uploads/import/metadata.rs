use crate::import_export::{fingerprint, read_rows, records};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use std::{collections::BTreeSet, path::Path};
use uuid::Uuid;

#[derive(Deserialize, Serialize)]
pub(super) struct Metadata {
    project_id: i64,
    id: i64,
    secret: String,
    filename: String,
    sha256: String,
    created_at: DateTime<Utc>,
    uploaded_by: Option<i64>,
}

pub(super) async fn read(
    db: &mut PgConnection,
    source: i64,
    metadata: &Path,
) -> Result<Vec<Metadata>> {
    let mut ids = BTreeSet::new();
    let mut entries = Vec::new();
    read_rows(metadata, |line, _| {
        let value: Metadata = serde_json::from_slice(line)?;
        ensure!(
            source > 0
                && value.project_id == source
                && (1..i64::MAX).contains(&value.id)
                && ids.insert(value.id),
            "Invalid or repeated source upload ID or project"
        );
        entries.push(value);
        Ok(())
    })?;
    if let Some(largest) = ids.last() {
        records::advance_identity_sequence(db, "project_uploads_id_seq", *largest).await?;
    }
    Ok(entries)
}

pub(super) async fn apply(
    db: &mut PgConnection,
    project: Uuid,
    entries: Vec<Metadata>,
    user_mapping: &Path,
    verified: &BTreeSet<(String, String)>,
) -> Result<()> {
    let users = records::users(user_mapping)?;
    for row in entries {
        ensure!(
            verified.contains(&(row.secret.clone(), row.filename.clone())),
            "Upload {} is absent from the verified file snapshot",
            row.id
        );
        let uploader = row
            .uploaded_by
            .map(|id| records::actor(&users, id))
            .transpose()?
            .map(|actor| actor.username);
        let digest = fingerprint(&(&row, &uploader))?;
        let (checksum, target, old_id, old_metadata): (
            Vec<u8>,
            Option<i64>,
            Option<i64>,
            Option<Vec<u8>>,
        ) = sqlx::query_as(
            "SELECT sha256,upload_id,source_upload_id,source_metadata_sha256
                FROM gitlab_upload_imports WHERE project_id=$1 AND secret=$2 AND filename=$3",
        )
        .bind(project)
        .bind(&row.secret)
        .bind(&row.filename)
        .fetch_optional(&mut *db)
        .await?
        .context("Verified attachment has no import receipt")?;
        ensure!(
            data_encoding::HEXLOWER.encode(&checksum) == row.sha256,
            "Upload {} metadata checksum differs from the verified file",
            row.id
        );
        if let Some(old) = old_id {
            ensure!(
                old == row.id && old_metadata.as_deref() == Some(digest.as_slice()),
                "Upload {} identity differs from the recorded snapshot",
                row.id
            );
            continue;
        }
        let conflict: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM project_uploads WHERE project_id=$1 AND id=$2 AND id IS DISTINCT FROM $3)",
        ).bind(project).bind(row.id).bind(target).fetch_one(&mut *db).await?;
        ensure!(
            !conflict,
            "Source upload ID {} identifies another attachment in the target project",
            row.id
        );
        sqlx::query(
            "UPDATE gitlab_upload_imports SET source_upload_id=$4,source_metadata_sha256=$5
                     WHERE project_id=$1 AND secret=$2 AND filename=$3",
        )
        .bind(project)
        .bind(&row.secret)
        .bind(&row.filename)
        .bind(row.id)
        .bind(digest)
        .execute(&mut *db)
        .await
        .with_context(|| format!("Reserve source upload ID {}", row.id))?;
        if let Some(id) = target {
            sqlx::query("UPDATE project_uploads SET created_at=$2,uploaded_by=$3 WHERE id=$1")
                .bind(id)
                .bind(row.created_at)
                .bind(uploader)
                .execute(&mut *db)
                .await
                .with_context(|| format!("Preserve uploader and time for upload {}", row.id))?;
        }
    }
    Ok(())
}
