use crate::{
    import_export::{Options, fingerprint, read_rows},
    v4::labels,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::BTreeMap;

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

fn read(options: &Options) -> Result<(BTreeMap<i64, Label>, usize)> {
    let mut rows = BTreeMap::new();
    let mut names = std::collections::BTreeSet::new();
    let mut skipped = 0;
    read_rows(&options.source, |line, number| {
        let row: Exported = serde_json::from_slice(line)
            .with_context(|| format!("invalid label on line {number}"))?;
        if row.project_id != Some(options.source_project)
            || row.group_id.is_some()
            || row.kind.as_deref() == Some("GroupLabel")
        {
            skipped += 1;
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
        let mut selected = row
            .priorities
            .iter()
            .filter(|p| p.project_id == options.source_project);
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
    Ok((rows, skipped))
}

pub async fn run(db: &PgPool, options: Options) -> Result<()> {
    let (labels, skipped) = read(&options)?;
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
        "{created} labels imported, {existing} previously imported, {skipped} outside the selected project"
    );
    Ok(())
}
