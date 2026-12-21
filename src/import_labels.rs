use crate::{
    import_export::{Options, fingerprint, read_rows},
    import_outcomes::{Ledger, OUTSIDE_PROJECT, Object, Receipt, Skips, Target},
    v4::labels,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use std::{collections::BTreeMap, path::Path};
use uuid::Uuid;

#[derive(Deserialize)]
struct Exported {
    id: i64,
    #[serde(rename = "type")]
    kind: Option<String>,
    project_id: Option<i64>,
    group_id: Option<i64>,
    title: String,
    color: String,
    description: Option<String>,
    priority: Option<i32>,
    #[serde(default)]
    priorities: Vec<Priority>,
    #[serde(default)]
    archived: bool,
    archived_at: Option<String>,
}
#[derive(Deserialize)]
struct Priority {
    project_id: i64,
    priority: i32,
}

#[derive(Serialize, PartialEq, Eq)]
struct Label {
    name: String,
    color: String,
    description: String,
    archived: bool,
    priority: Option<i32>,
}

fn read(source: &Path, project: i64) -> Result<(BTreeMap<i64, Label>, Skips)> {
    let mut rows = BTreeMap::new();
    let mut names = std::collections::BTreeSet::new();
    let mut skips = Skips::default();
    read_rows(source, |line, number| {
        let row: Exported = serde_json::from_slice(line)
            .with_context(|| format!("invalid label on line {number}"))?;
        if row.project_id != Some(project)
            || row.group_id.is_some()
            || row.kind.as_deref() == Some("GroupLabel")
        {
            skips.skip(Object::Labels, Some(row.id.to_string()), OUTSIDE_PROJECT);
            return Ok(());
        }
        ensure!(
            row.kind.as_deref().is_none_or(|v| v == "ProjectLabel"),
            "unknown project label type on line {number}"
        );
        let name = labels::name(&row.title)
            .map_err(|e| anyhow::anyhow!(e.1))?
            .to_owned();
        labels::color(&row.color).map_err(|e| anyhow::anyhow!(e.1))?;
        let description = row.description.unwrap_or_default();
        ensure!(
            row.id > 0 && description.len() <= 4096 && !description.contains('\0'),
            "invalid label on line {number}"
        );
        let mut selected = row.priorities.iter().filter(|p| p.project_id == project);
        let priority = selected.next().map(|p| p.priority).or(row.priority);
        ensure!(
            selected.next().is_none(),
            "ambiguous priority on line {number}"
        );
        let label = Label {
            name: name.clone(),
            color: row.color,
            description,
            archived: row.archived || row.archived_at.is_some(),
            priority,
        };
        ensure!(
            names.insert(name) && rows.insert(row.id, label).is_none(),
            "duplicate project label on line {number}"
        );
        Ok(())
    })?;
    Ok((rows, skips))
}

pub async fn run(db: &PgPool, options: Options) -> Result<()> {
    let (labels, skips) = read(&options.source, options.source_project)?;
    let mut tx = db.begin().await?;
    let project = options.target(&mut tx).await?;
    let mut created = 0;
    let mut existing = 0;
    for (source_id, label) in labels {
        let fingerprint = fingerprint(&label)?;
        let previous:Option<Vec<u8>>=sqlx::query_scalar("SELECT fingerprint FROM gitlab_label_imports WHERE target_project=$1 AND source_project=$2 AND source_label=$3")
            .bind(project).bind(options.source_project).bind(source_id).fetch_optional(&mut *tx).await?;
        if let Some(previous) = previous {
            ensure!(
                previous == fingerprint,
                "source label {source_id} changed since import"
            );
            existing += 1;
            continue;
        }
        let id:i64=sqlx::query_scalar("INSERT INTO project_labels(project_id,name,color,description,archived,priority) VALUES($1,$2,$3,$4,$5,$6)
            ON CONFLICT(project_id,name) DO NOTHING RETURNING id").bind(project).bind(&label.name).bind(&label.color).bind(&label.description)
            .bind(label.archived).bind(label.priority).fetch_optional(&mut *tx).await?.with_context(||format!("target label name already exists for source label {source_id}"))?;
        sqlx::query("INSERT INTO gitlab_label_imports(target_project,source_project,source_label,label_id,fingerprint) VALUES($1,$2,$3,$4,$5)")
            .bind(project).bind(options.source_project).bind(source_id).bind(id).bind(fingerprint).execute(&mut *tx).await?;
        created += 1;
    }
    tx.commit().await?;
    println!(
        "{created} labels imported, {existing} previously imported, {} outside the selected project",
        skips.count(Object::Labels)
    );
    Ok(())
}

/// Compare exported labels with their receipts and the live rows.
pub(crate) async fn reconcile(
    db: &mut PgConnection,
    target: Uuid,
    project: i64,
    source: &Path,
    ledger: &mut Ledger,
) -> Result<()> {
    #[derive(sqlx::FromRow)]
    struct Row {
        source_label: i64,
        fingerprint: Vec<u8>,
        id: Option<i64>,
        name: Option<String>,
        color: Option<String>,
        description: Option<String>,
        archived: Option<bool>,
        priority: Option<i32>,
    }
    let Some((labels, skips)) = ledger.accept(&[Object::Labels], read(source, project)) else {
        return Ok(());
    };
    ledger.add_skips(skips);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT i.source_label,i.fingerprint,l.id,l.name,l.color,l.description,l.archived,l.priority
         FROM gitlab_label_imports i
         LEFT JOIN project_labels l ON l.id=i.label_id AND l.project_id=i.target_project
         WHERE i.target_project=$1 AND i.source_project=$2",
    )
    .bind(target)
    .bind(project)
    .fetch_all(db)
    .await?;
    let mut rows: BTreeMap<_, _> = rows
        .into_iter()
        .map(|row| (row.source_label, row))
        .collect();
    for (id, label) in labels {
        let digest = fingerprint(&label)?;
        let receipt = rows.remove(&id).map(|row| Receipt {
            source_matches: row.fingerprint == digest,
            live: row.id.map(|id| {
                let live = Label {
                    name: row.name.unwrap_or_default(),
                    color: row.color.unwrap_or_default(),
                    description: row.description.unwrap_or_default(),
                    archived: row.archived.unwrap_or_default(),
                    priority: row.priority,
                };
                (Target::new(id, None), live == label)
            }),
        });
        ledger.record(Object::Labels, id, Some(&digest), receipt);
    }
    Ok(())
}
