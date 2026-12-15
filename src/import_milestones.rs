use crate::import_export::{Options, fingerprint, read_rows};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
struct Scope {
    project_id: Option<i64>,
    group_id: Option<i64>,
}
#[derive(Deserialize, Serialize)]
struct Milestone {
    id: i64,
    iid: i64,
    title: String,
    description: Option<String>,
    state: String,
    start_date: Option<NaiveDate>,
    due_date: Option<NaiveDate>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

pub async fn run(db: &PgPool, options: Options) -> Result<()> {
    let mut rows = BTreeMap::new();
    let mut iids = BTreeSet::new();
    let mut skipped = 0;
    read_rows(&options.source, |line, _| {
        let scope: Scope = serde_json::from_slice(line)?;
        if scope.project_id != Some(options.source_project) || scope.group_id.is_some() {
            skipped += 1;
            return Ok(());
        }
        let row: Milestone = serde_json::from_slice(line)?;
        ensure!(
            row.id > 0 && (1..i64::MAX).contains(&row.iid),
            "invalid milestone ID or IID"
        );
        ensure!(
            matches!(row.state.as_str(), "active" | "closed"),
            "invalid milestone state"
        );
        ensure!(
            !row.title.trim().is_empty() && row.title.len() <= 255 && !row.title.contains('\0'),
            "invalid milestone title"
        );
        ensure!(
            row.description
                .as_ref()
                .is_none_or(|s| s.len() <= 65536 && !s.contains('\0')),
            "invalid milestone description"
        );
        ensure!(
            row.start_date.zip(row.due_date).is_none_or(|(a, b)| a <= b),
            "milestone due date precedes start date"
        );
        ensure!(
            iids.insert(row.iid) && rows.insert(row.id, row).is_none(),
            "duplicate milestone ID or IID"
        );
        Ok(())
    })?;
    let mut tx = db.begin().await?;
    let project = options.target(&mut tx).await?;
    // Lock the same allocator used by the live API before inserting any imported IID.
    if let Some(max) = iids.last() {
        sqlx::query("INSERT INTO milestone_counters(project_id,last_iid) VALUES($1,$2)
                     ON CONFLICT(project_id) DO UPDATE SET last_iid=greatest(milestone_counters.last_iid,excluded.last_iid)")
            .bind(project).bind(max).execute(&mut *tx).await?;
    }
    let mut created = 0;
    let mut existing = 0;
    for (source_id, row) in rows {
        let hash = fingerprint(&row)?;
        let previous: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT fingerprint FROM gitlab_milestone_imports
                WHERE target_project=$1 AND source_project=$2 AND source_milestone=$3",
        )
        .bind(project)
        .bind(options.source_project)
        .bind(source_id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(previous) = previous {
            ensure!(
                previous == hash,
                "source milestone {source_id} changed since import"
            );
            existing += 1;
            continue;
        }
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO project_milestones
            (project_id,iid,title,description,state,start_date,due_date,created_at,updated_at)
            VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT DO NOTHING RETURNING id",
        )
        .bind(project)
        .bind(row.iid)
        .bind(row.title)
        .bind(row.description.unwrap_or_default())
        .bind(row.state)
        .bind(row.start_date)
        .bind(row.due_date)
        .bind(row.created_at)
        .bind(row.updated_at)
        .fetch_optional(&mut *tx)
        .await?
        .with_context(|| {
            format!("target milestone IID or title already exists for source milestone {source_id}")
        })?;
        sqlx::query("INSERT INTO gitlab_milestone_imports(target_project,source_project,source_milestone,milestone_id,fingerprint)
            VALUES($1,$2,$3,$4,$5)").bind(project).bind(options.source_project).bind(source_id).bind(id).bind(hash).execute(&mut *tx).await?;
        created += 1;
    }
    tx.commit().await?;
    println!(
        "{created} milestones imported, {existing} previously imported, {skipped} outside the selected project"
    );
    Ok(())
}
