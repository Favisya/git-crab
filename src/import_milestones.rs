use crate::{
    import_export::{Options, fingerprint, read_rows},
    import_outcomes::{Ledger, OUTSIDE_PROJECT, Object, Receipt, Skips, Target},
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use uuid::Uuid;

#[derive(Deserialize)]
struct Scope {
    id: Option<i64>,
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

fn read(source: &Path, project: i64) -> Result<(BTreeMap<i64, Milestone>, Skips)> {
    let mut rows = BTreeMap::new();
    let mut iids = BTreeSet::new();
    let mut skips = Skips::default();
    read_rows(source, |line, _| {
        let scope: Scope = serde_json::from_slice(line)?;
        if scope.project_id != Some(project) || scope.group_id.is_some() {
            let source_id = scope.id.map(|id| id.to_string());
            skips.skip(Object::Milestones, source_id, OUTSIDE_PROJECT);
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
    Ok((rows, skips))
}

pub async fn run(db: &PgPool, options: Options) -> Result<()> {
    let (rows, skips) = read(&options.source, options.source_project)?;
    let mut tx = db.begin().await?;
    let project = options.target(&mut tx).await?;
    // Lock the same allocator used by the live API before inserting any imported IID.
    if let Some(max) = rows.values().map(|row| row.iid).max() {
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
        "{created} milestones imported, {existing} previously imported, {} outside the selected project",
        skips.count(Object::Milestones)
    );
    Ok(())
}

/// Compare exported milestones with their receipts and the live rows.
pub(crate) async fn reconcile(
    db: &mut PgConnection,
    target: Uuid,
    project: i64,
    source: &Path,
    ledger: &mut Ledger,
) -> Result<()> {
    #[derive(sqlx::FromRow)]
    struct Row {
        source_milestone: i64,
        fingerprint: Vec<u8>,
        id: Option<i64>,
        iid: Option<i64>,
        title: Option<String>,
        description: Option<String>,
        state: Option<String>,
        start_date: Option<NaiveDate>,
        due_date: Option<NaiveDate>,
    }
    let Some((milestones, skips)) = ledger.accept(&[Object::Milestones], read(source, project))
    else {
        return Ok(());
    };
    ledger.add_skips(skips);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT i.source_milestone,i.fingerprint,m.id,m.iid,m.title,m.description,m.state,
                m.start_date,m.due_date
         FROM gitlab_milestone_imports i
         LEFT JOIN project_milestones m ON m.id=i.milestone_id AND m.project_id=i.target_project
         WHERE i.target_project=$1 AND i.source_project=$2",
    )
    .bind(target)
    .bind(project)
    .fetch_all(db)
    .await?;
    let mut rows: BTreeMap<_, _> = rows
        .into_iter()
        .map(|row| (row.source_milestone, row))
        .collect();
    for (id, milestone) in milestones {
        let digest = fingerprint(&milestone)?;
        let receipt = rows.remove(&id).map(|row| Receipt {
            source_matches: row.fingerprint == digest,
            live: row.id.map(|id| {
                let matches = row.iid == Some(milestone.iid)
                    && row.title.as_ref() == Some(&milestone.title)
                    && row.description.as_deref()
                        == Some(milestone.description.as_deref().unwrap_or_default())
                    && row.state.as_ref() == Some(&milestone.state)
                    && row.start_date == milestone.start_date
                    && row.due_date == milestone.due_date;
                (Target::new(id, row.iid), matches)
            }),
        });
        ledger.record(Object::Milestones, id, Some(&digest), receipt);
    }
    Ok(())
}
