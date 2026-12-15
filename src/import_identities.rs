use crate::import_export::read_rows;
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashMap, io::Write, path::PathBuf};

#[derive(clap::Args)]
pub struct Options {
    /// One extracted labels, milestones, issues, or merge_requests NDJSON file.
    #[arg(long)]
    source: PathBuf,
    /// Output from scripts/export-project-identities.sql on the same source CE snapshot.
    #[arg(long)]
    identities: PathBuf,
    #[arg(long, value_parser=clap::value_parser!(i64).range(1..))]
    source_project: i64,
    /// New NDJSON file. An existing file is never overwritten.
    #[arg(long)]
    output: PathBuf,
}

#[derive(Deserialize)]
struct Entry {
    project: i64,
    #[serde(flatten)]
    data: Record,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Record {
    Project,
    ProjectMembers {
        id: i64,
        user: Option<i64>,
        level: i64,
        expires: Option<String>,
        created_ms: i64,
        restricted: bool,
    },
    Issues {
        id: i64,
        iid: i64,
        created_ms: i64,
    },
    MergeRequests {
        id: i64,
        iid: i64,
        created_ms: i64,
    },
    Milestones {
        id: i64,
        iid: i64,
        created_ms: i64,
    },
    Labels {
        id: i64,
        title: String,
        created_ms: i64,
    },
    Notes {
        id: i64,
        parent: i64,
        parent_type: String,
        actor: Option<i64>,
        thread: Option<String>,
        created_ms: i64,
        restricted: bool,
    },
}

#[derive(Hash, PartialEq, Eq)]
enum Key {
    Member {
        user: Option<i64>,
        level: i64,
        expires: Option<String>,
    },
    Issue(i64),
    Review(i64),
    Milestone(i64),
    Label(String),
    Note {
        parent_type: String,
        parent: i64,
        author: Option<i64>,
        thread: Option<String>,
    },
}

#[derive(Clone, Copy)]
struct Match {
    id: i64,
    restricted: bool,
}

// Multiple notes may share the same author, discussion and export millisecond.
// Leave ambiguous keys unresolved instead of assigning a receipt to an arbitrary note.
type Index = HashMap<(Key, i64), Option<Match>>;

fn index(options: &Options) -> Result<Index> {
    let mut rows = Index::new();
    let mut header = false;
    read_rows(&options.identities, |line, _| {
        let entry: Entry = serde_json::from_slice(line)?;
        ensure!(
            entry.project == options.source_project,
            "identity manifest belongs to another project"
        );
        let (key, time, id, restricted) = match entry.data {
            Record::Project => {
                ensure!(!header, "duplicate source project header");
                header = true;
                return Ok(());
            }
            Record::ProjectMembers {
                id,
                user,
                level,
                expires,
                created_ms,
                restricted,
            } => (
                Key::Member {
                    user,
                    level,
                    expires,
                },
                created_ms,
                id,
                restricted,
            ),
            Record::Issues {
                id,
                iid,
                created_ms,
            } => (Key::Issue(iid), created_ms, id, false),
            Record::MergeRequests {
                id,
                iid,
                created_ms,
            } => (Key::Review(iid), created_ms, id, false),
            Record::Milestones {
                id,
                iid,
                created_ms,
            } => (Key::Milestone(iid), created_ms, id, false),
            Record::Labels {
                id,
                title,
                created_ms,
            } => (Key::Label(title), created_ms, id, false),
            Record::Notes {
                id,
                parent,
                parent_type,
                actor,
                thread,
                created_ms,
                restricted,
            } => (
                Key::Note {
                    parent_type,
                    parent,
                    author: actor,
                    thread,
                },
                created_ms,
                id,
                restricted,
            ),
        };
        ensure!(id > 0, "invalid source database ID");
        rows.entry((key, time))
            .and_modify(|value| *value = None)
            .or_insert(Some(Match { id, restricted }));
        Ok(())
    })?;
    ensure!(header, "source project missing from identity manifest");
    Ok(rows)
}

fn identify(row: &mut Value, key: Key, index: &Index) -> Result<Match> {
    let created: DateTime<Utc> = serde_json::from_value(row["created_at"].clone())?;
    let found = index
        .get(&(key, created.timestamp_millis()))
        .context("no source identity matches the exported record and its creation time")?
        .context("ambiguous source identity at export timestamp precision")?;
    ensure!(
        row["id"].is_null() || row["id"].as_i64() == Some(found.id),
        "existing record ID conflicts with source database"
    );
    row["id"] = Value::from(found.id);
    Ok(found)
}

fn text(row: &Value, column: &str) -> Result<String> {
    Ok(row[column]
        .as_str()
        .with_context(|| format!("missing {column}"))?
        .to_owned())
}

fn project_metadata(row: &mut Value, kind: &str, project: i64, index: &Index) -> Result<()> {
    // Existing importers explicitly omit group/inherited metadata.
    if !row["group_id"].is_null() || row["type"] == "GroupLabel" {
        return Ok(());
    }
    ensure!(
        row["project_id"].as_i64() == Some(project),
        "metadata belongs to another project"
    );
    let key = if kind == "labels" {
        Key::Label(text(row, "title")?)
    } else {
        Key::Milestone(row["iid"].as_i64().context("missing milestone IID")?)
    };
    identify(row, key, index)?;
    Ok(())
}

fn enrich(row: &mut Value, kind: &str, project: i64, index: &Index) -> Result<()> {
    ensure!(row.is_object(), "expected a relation object");
    if kind == "project_members" {
        ensure!(
            row["source_type"] == "Project"
                && (row["source_id"].is_null() || row["source_id"].as_i64() == Some(project)),
            "membership belongs to another source"
        );
        let user = serde_json::from_value(row["user_id"].clone())?;
        ensure!(
            row["user"]["id"].is_null() || row["user"]["id"].as_i64() == user,
            "nested membership user differs"
        );
        let found = identify(
            row,
            Key::Member {
                user,
                level: row["access_level"]
                    .as_i64()
                    .context("missing source access level")?,
                expires: serde_json::from_value(row["expires_at"].clone())?,
            },
            index,
        )?;
        row["source_id"] = Value::from(project);
        if found.restricted {
            row["forge_import_restricted"] = Value::Bool(true);
        }
        return Ok(());
    }
    if kind == "labels" || kind == "milestones" {
        return project_metadata(row, kind, project, index);
    }
    let (scope, parent_type) = if kind == "issues" {
        ("project_id", "Issue")
    } else {
        ("target_project_id", "MergeRequest")
    };
    ensure!(
        row[scope].as_i64() == Some(project),
        "record belongs to another project"
    );
    let iid = row["iid"].as_i64().context("missing IID")?;
    let key = if kind == "issues" {
        Key::Issue(iid)
    } else {
        Key::Review(iid)
    };
    let parent = identify(row, key, index)?.id;
    if let Some(value) = row.get_mut("milestone").filter(|r| !r.is_null()) {
        project_metadata(value, "milestones", project, index)?;
    }
    if let Some(links) = row.get_mut("label_links") {
        for link in links.as_array_mut().context("invalid label links")? {
            if let Some(label) = link.get_mut("label").filter(|r| !r.is_null()) {
                project_metadata(label, "labels", project, index)?;
            }
        }
    }
    if let Some(notes) = row.get_mut("notes") {
        for note in notes.as_array_mut().context("invalid notes")? {
            ensure!(
                note["project_id"].as_i64() == Some(project)
                    && note["noteable_type"] == parent_type,
                "note belongs to a different parent or project"
            );
            let key = Key::Note {
                parent_type: parent_type.to_owned(),
                parent,
                author: serde_json::from_value(note["author_id"].clone())?,
                thread: serde_json::from_value(note["discussion_id"].clone())?,
            };
            let found = identify(note, key, index)?;
            if found.restricted {
                note["internal"] = Value::Bool(true);
            }
        }
    }
    Ok(())
}

pub fn run(options: Options) -> Result<()> {
    let kind = options
        .source
        .file_stem()
        .and_then(|s| s.to_str())
        .context("missing relation name")?;
    if !matches!(
        kind,
        "issues" | "merge_requests" | "labels" | "milestones" | "project_members"
    ) {
        bail!("unsupported relation file");
    }
    let index = index(&options)?;
    let dir = options
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    let mut count = 0;
    read_rows(&options.source, |line, _| {
        let mut row: Value = serde_json::from_slice(line)?;
        if !row.is_null() {
            enrich(&mut row, kind, options.source_project, &index)?;
            serde_json::to_writer(&mut temporary, &row)?;
            writeln!(temporary)?;
            count += 1;
        }
        Ok(())
    })?;
    temporary.as_file().sync_all()?;
    temporary.persist_noclobber(&options.output)?;
    std::fs::File::open(dir)?.sync_all()?;
    println!(
        "Prepared {count} {kind} records for source project {}.",
        options.source_project
    );
    Ok(())
}
