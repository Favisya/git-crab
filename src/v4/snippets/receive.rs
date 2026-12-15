use super::{
    Access, LookupScope, MAIN, MAX_CONTENT, PREPARED, files::Files, load, lookup, repository_lock,
};
use crate::{
    App,
    access::{WebResult, internal},
    projects::git,
    push_access::Credential,
    repository::Repo,
    v4::{bad_request, issues::forbidden},
};
use std::{fs::File, path::Path, process::Stdio};
use tempfile::TempDir;
use uuid::Uuid;

pub(crate) struct Stage {
    root: TempDir,
    repo: Repo,
    canonical: Repo,
    snippet: i64,
    project: Option<String>,
    previous: String,
    _lock: File,
}

pub(crate) async fn writable(
    app: &App,
    snippet: i64,
    actor: &str,
    project_path: Option<&str>,
) -> WebResult<(Uuid, String)> {
    let (project, snippet) = lookup(
        app,
        actor,
        snippet,
        LookupScope::for_route(project_path, false),
        Access::Edit,
    )
    .await?;
    if let Some(project) = project {
        let mut tx = app.db.begin().await.map_err(internal)?;
        project.writable(&mut tx).await?;
        tx.commit().await.map_err(internal)?;
    }
    Ok((snippet.repo_id, snippet.head))
}

impl Stage {
    pub(crate) async fn new(
        app: &App,
        snippet: i64,
        actor: &str,
        project: Option<&str>,
    ) -> WebResult<Self> {
        let (repo_id, _) = writable(app, snippet, actor, project).await?;
        let canonical = Repo::for_import(
            repo_id,
            app.repos.join(format!("{repo_id}.git")),
            actor.to_owned(),
        );
        let lock = repository_lock(&canonical, true)?;
        let (_, previous) = writable(app, snippet, actor, project).await?;
        canonical
            .read(&["update-ref", MAIN, &previous], 128)
            .await?;
        let root = tempfile::tempdir().map_err(internal)?;
        let repo = Repo::for_import(repo_id, root.path().join("snippet.git"), actor.to_owned());
        let cloned = git()
            .args(["clone", "--bare", "--shared", "--no-tags", "--template="])
            .arg(&canonical.path)
            .arg(&repo.path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map_err(internal)?;
        if !cloned.success() {
            return Err(internal("Could not stage snippet repository"));
        }
        Ok(Self {
            root,
            repo,
            canonical,
            snippet,
            project: project.map(str::to_owned),
            previous,
            _lock: lock,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.repo.path
    }

    pub(crate) fn root(&self) -> &Path {
        self.root.path()
    }

    pub(crate) async fn finish(&self, app: &App, credential: Credential) -> WebResult<()> {
        let actor = &self.repo.actor;
        let head = self
            .repo
            .commit(Some(MAIN))
            .await?
            .ok_or_else(|| bad_request("Missing snippet branch"))?;
        if head == self.previous {
            return Ok(());
        }
        let revisions = self
            .repo
            .read(
                &[
                    "rev-list",
                    "--max-count=129",
                    &format!("{}..{head}", self.previous),
                ],
                8192,
            )
            .await?;
        let revisions = std::str::from_utf8(&revisions).map_err(internal)?;
        if revisions.lines().count() > 128 {
            return Err(bad_request("Snippet push exceeds the commit limit"));
        }
        let mut paths = Vec::new();
        for commit in revisions.lines() {
            let entries = checked_tree(&self.repo, commit).await?;
            if commit == head {
                paths = entries;
            }
        }
        if paths.is_empty() {
            return Err(bad_request("Missing snippet changes"));
        }

        let mut tx = app.db.begin().await.map_err(internal)?;
        super::super::groups::lock_shared(&mut tx).await?;
        if !credential.valid(&mut tx, actor).await.map_err(internal)? {
            return Err(forbidden());
        }
        let scope = LookupScope::for_route(self.project.as_deref(), false);
        let project = scope.project(&mut tx, actor, self.snippet).await?;
        if let Some(project) = &project {
            project.writable(&mut tx).await?;
        }
        let snippet = load(
            &mut tx,
            self.snippet,
            actor,
            project.as_ref(),
            Access::Edit,
            false,
        )
        .await?;
        if snippet.repo_id != self.repo.id || snippet.head != self.previous {
            return Err(forbidden());
        }
        let source = self
            .repo
            .path
            .to_str()
            .ok_or_else(|| internal("Invalid snippet staging path"))?;
        self.canonical
            .read(
                &[
                    "-c",
                    "protocol.file.allow=always",
                    "fetch",
                    "--no-tags",
                    "--no-write-fetch-head",
                    source,
                    "+refs/heads/main:refs/forge/snippet-prepared",
                ],
                1024,
            )
            .await?;
        sqlx::query(
            "UPDATE snippets SET head=$2,file_paths=$3,updated_at=clock_timestamp() WHERE id=$1",
        )
        .bind(self.snippet)
        .bind(&head)
        .bind(paths)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        self.canonical
            .read(&["update-ref", MAIN, &head], 128)
            .await?;
        self.canonical
            .read(&["update-ref", "-d", PREPARED, &head], 128)
            .await?;
        Ok(())
    }
}

pub(super) async fn checked_tree(repo: &Repo, head: &str) -> WebResult<Vec<String>> {
    let files = Files::load(repo, head).await?;
    let paths = files.paths()?;
    for path in &paths {
        let size = repo
            .read(&["cat-file", "-s", &format!("{head}:{path}")], 64)
            .await?;
        let size = std::str::from_utf8(&size)
            .map_err(internal)?
            .trim()
            .parse::<usize>()
            .map_err(internal)?;
        if size > MAX_CONTENT {
            return Err(bad_request("Snippet file is too large"));
        }
    }
    Ok(paths)
}
