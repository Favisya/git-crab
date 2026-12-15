use super::{MEDIA, access};
use crate::{
    App,
    access::{Permission, WebError, WebResult, internal, missing},
    repository::{Repo, clean_path},
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::{self, BufRead, BufReader, Seek},
    path::Path as FsPath,
    process::{Command, Stdio},
};

const STORE: &str = "forge-lfs-locks.json";
#[derive(Clone, Serialize, Deserialize)]
struct Owner {
    name: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Lock {
    id: String,
    path: String,
    owner: Owner,
    locked_at: chrono::DateTime<chrono::Utc>,
}
#[derive(Default, Serialize, Deserialize)]
struct Registry {
    last_id: u64,
    locks: BTreeMap<u64, Lock>,
}

fn read(root: &FsPath) -> Result<Registry> {
    match File::open(root.join(STORE)) {
        Ok(file) => Ok(serde_json::from_reader(BufReader::new(file))?),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Default::default()),
        Err(err) => Err(err.into()),
    }
}
fn save(root: &FsPath, dir: &File, registry: &Registry) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(&mut temp, registry)?;
    temp.as_file().sync_all()?;
    temp.persist(root.join(STORE))?;
    dir.sync_all()?;
    Ok(())
}
fn reply(status: StatusCode, value: serde_json::Value) -> Response {
    (status, [(header::CONTENT_TYPE, MEDIA)], Json(value)).into_response()
}
#[derive(Deserialize)]
pub(super) struct New {
    path: String,
}
pub(super) async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Path((owner, project)): Path<(String, String)>,
    Json(input): Json<New>,
) -> WebResult<Response> {
    let repo = access(&app, &headers, &owner, &project, Permission::Write).await?;
    clean_path(&input.path)?;
    if input.path.is_empty() {
        return Err(super::invalid("A lock requires a repository-relative path"));
    }
    tokio::task::spawn_blocking(move || {
        let dir = File::open(&repo.path).map_err(internal)?;
        dir.lock().map_err(internal)?;
        let mut state = read(&repo.path).map_err(internal)?;
        if let Some(existing) = state.locks.values().find(|lock| lock.path == input.path) {
            return Ok(reply(
                StatusCode::CONFLICT,
                json!({"message":"Path already locked","lock":existing}),
            ));
        }
        if state.locks.len() >= 4096 {
            return Err(WebError(StatusCode::CONFLICT, "Project lock limit reached"));
        }
        state.last_id = state
            .last_id
            .checked_add(1)
            .ok_or_else(|| internal("lock ID exhausted"))?;
        let lock = Lock {
            id: state.last_id.to_string(),
            path: input.path,
            owner: Owner { name: repo.actor },
            locked_at: std::time::SystemTime::now().into(),
        };
        state.locks.insert(state.last_id, lock.clone());
        save(&repo.path, &dir, &state).map_err(internal)?;
        Ok(reply(StatusCode::CREATED, json!({"lock":lock})))
    })
    .await
    .map_err(internal)?
}

#[derive(Deserialize, Default)]
pub(super) struct Filter {
    id: Option<String>,
    path: Option<String>,
    cursor: Option<String>,
    limit: Option<usize>,
}
async fn page(repo: Repo, q: Filter, verify: bool) -> WebResult<Response> {
    let limit = q.limit.unwrap_or(100);
    if !(1..=1000).contains(&limit) {
        return Err(super::invalid("Lock page size must be between 1 and 1000"));
    }
    let cursor = q
        .cursor
        .as_deref()
        .unwrap_or("0")
        .parse::<u64>()
        .map_err(|_| super::invalid("Invalid lock cursor"))?;
    tokio::task::spawn_blocking(move || {
        // Writers publish a complete snapshot with rename. A single read sees
        // either revision without waiting for a long-running receive-pack.
        let state = read(&repo.path).map_err(internal)?;
        let mut iter = state
            .locks
            .range((
                std::ops::Bound::Excluded(cursor),
                std::ops::Bound::Unbounded,
            ))
            .map(|(_, lock)| lock)
            .filter(|lock| {
                q.path.as_ref().is_none_or(|p| p == &lock.path)
                    && q.id.as_ref().is_none_or(|id| id == &lock.id)
            });
        let rows: Vec<_> = iter.by_ref().take(limit).collect();
        let next = iter.next().and_then(|_| rows.last()).map(|l| l.id.clone());
        let mut obj = if verify {
            let (ours, theirs): (Vec<_>, Vec<_>) =
                rows.into_iter().partition(|l| l.owner.name == repo.actor);
            json!({"ours":ours,"theirs":theirs})
        } else {
            json!({"locks":rows})
        };
        if let Some(next) = next {
            obj["next_cursor"] = next.into();
        }
        Ok(reply(StatusCode::OK, obj))
    })
    .await
    .map_err(internal)?
}
pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Path((owner, project)): Path<(String, String)>,
    Query(q): Query<Filter>,
) -> WebResult<Response> {
    page(
        access(&app, &headers, &owner, &project, Permission::Read).await?,
        q,
        false,
    )
    .await
}
pub(super) async fn verify(
    State(app): State<App>,
    headers: HeaderMap,
    Path((owner, project)): Path<(String, String)>,
    input: Option<Json<Filter>>,
) -> WebResult<Response> {
    page(
        access(&app, &headers, &owner, &project, Permission::Write).await?,
        input.unwrap_or_default().0,
        true,
    )
    .await
}
#[derive(Deserialize, Default)]
pub(super) struct Unlock {
    #[serde(default)]
    force: bool,
}
pub(super) async fn unlock(
    State(app): State<App>,
    headers: HeaderMap,
    Path((owner, project, id)): Path<(String, String, u64)>,
    input: Option<Json<Unlock>>,
) -> WebResult<Response> {
    let repo = access(&app, &headers, &owner, &project, Permission::Write).await?;
    let force = input.unwrap_or_default().0.force;
    tokio::task::spawn_blocking(move || {
        let dir = File::open(&repo.path).map_err(internal)?;
        dir.lock().map_err(internal)?;
        let mut state = read(&repo.path).map_err(internal)?;
        let lock = state.locks.remove(&id).ok_or_else(missing)?;
        if lock.owner.name != repo.actor && !(force && repo.permission >= Permission::Maintain) {
            return Err(WebError(
                StatusCode::FORBIDDEN,
                "Only the lock holder or a project owner using force can unlock this path",
            ));
        }
        save(&repo.path, &dir, &state).map_err(internal)?;
        Ok(reply(StatusCode::OK, json!({"lock":lock})))
    })
    .await
    .map_err(internal)?
}

fn other_paths(root: &FsPath, actor: Option<&str>) -> Result<HashMap<Vec<u8>, String>> {
    Ok(read(root)?
        .locks
        .into_values()
        .filter(|lock| Some(lock.owner.name.as_str()) != actor)
        .map(|lock| (lock.path.into_bytes(), lock.owner.name))
        .collect())
}

// Git quotes special filenames unless -z is used. All path checks here match
// the original bytes and consider both sides of a rename as separate changes.
fn changed(command: &mut Command, paths: &HashMap<Vec<u8>, String>) -> Result<Option<String>> {
    let mut child = command.stdout(Stdio::piped()).spawn()?;
    let output = child.stdout.take().context("missing git path stream")?;
    let scan = (|| -> Result<Option<String>> {
        let mut reader = BufReader::new(output);
        let mut field = Vec::new();
        loop {
            field.clear();
            if reader.read_until(0, &mut field)? == 0 {
                return Ok(None);
            }
            let path = field
                .strip_suffix(&[0])
                .context("invalid git path record")?;
            if let Some(owner) = paths.get(path) {
                return Ok(Some(format!(
                    "{} is locked in Git LFS by @{owner}",
                    String::from_utf8_lossy(path)
                )));
            }
        }
    })();
    if !matches!(scan, Ok(None)) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    if matches!(scan, Ok(None)) {
        ensure!(status.success(), "Git path comparison failed");
    }
    scan
}

pub(crate) fn check_push(
    root: &FsPath,
    mut revisions: File,
    mut pairs: File,
    deploy: bool,
) -> Result<()> {
    let actor = std::env::var("FORGE_PUSH_USER").context("missing authenticated push identity")?;
    let paths = other_paths(root, (!deploy).then_some(actor.as_str()))?;
    if paths.is_empty() {
        return Ok(());
    }
    pairs.rewind()?;
    let changes = changed(
        Command::new("git")
            .current_dir(root)
            .args([
                "diff-tree",
                "--stdin",
                "-r",
                "--no-commit-id",
                "--no-renames",
                "--name-only",
                "-z",
            ])
            .stdin(pairs),
        &paths,
    )?;
    if let Some(reason) = changes {
        anyhow::bail!("{reason}");
    }
    revisions.rewind()?;
    let changes = changed(
        Command::new("git")
            .current_dir(root)
            .args([
                "log",
                "--format=",
                "--name-only",
                "-z",
                "--no-renames",
                "--root",
                "--diff-merges=first-parent",
                "--not",
                "--all",
                "--stdin",
            ])
            .stdin(revisions),
        &paths,
    )?;
    if let Some(reason) = changes {
        anyhow::bail!("{reason}");
    }
    Ok(())
}

// Keep the shared policy lock through update-ref, including requests merged
// over the REST API. Lock creation or removal waits for ref publication.
pub(crate) async fn guard_merge(repo: &Repo, base: &str, result: &str) -> WebResult<File> {
    let path = repo.path.clone();
    let actor = repo.actor.clone();
    let (base, result) = (base.to_owned(), result.to_owned());
    tokio::task::spawn_blocking(move || {
        let dir = File::open(&path).map_err(internal)?;
        dir.lock_shared().map_err(internal)?;
        let locks = other_paths(&path, Some(&actor)).map_err(internal)?;
        if !locks.is_empty()
            && changed(
                crate::projects::git()
                    .into_std()
                    .current_dir(&path)
                    .args([
                        "diff",
                        "--no-ext-diff",
                        "--no-textconv",
                        "--no-renames",
                        "--name-only",
                        "-z",
                        &base,
                        &result,
                        "--",
                    ])
                    .stdin(Stdio::null()),
                &locks,
            )
            .map_err(internal)?
            .is_some()
        {
            return Err(WebError(
                StatusCode::CONFLICT,
                "A changed path is locked in Git LFS by another user",
            ));
        }
        Ok(dir)
    })
    .await
    .map_err(internal)?
}
