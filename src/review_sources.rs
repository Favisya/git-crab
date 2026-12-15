// A fork MR publishes only the proposed branch's reachable history into the target.
// Its hidden ref also keeps that history available to ordinary review/diff code.
use crate::{
    access::{Permission, WebError, WebResult, internal, missing},
    project_contribution,
    projects::git,
    repository::Repo,
};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};
use std::{ffi::OsStr, os::fd::OwnedFd, path::PathBuf, process::Stdio, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

#[derive(sqlx::FromRow)]
pub(crate) struct Source {
    pub id: Option<Uuid>,
    pub detached: bool,
    pub initial_sha: Option<String>,
    pub project: Uuid,
    pub author: String,
    pub branch: String,
}

pub(crate) fn reference(id: Uuid) -> String {
    format!("refs/forge/proposals/{id}")
}
fn conflict() -> WebError {
    WebError(
        StatusCode::CONFLICT,
        "The proposed branch changed; reload the request",
    )
}

pub(crate) async fn lookup(db: &PgPool, id: Uuid) -> WebResult<Option<Source>> {
    sqlx::query_as(
        "SELECT s.review_id AS id,s.detached,s.initial_sha,s.source_project_id AS project,r.author,r.source_branch AS branch
        FROM review_sources s JOIN reviews r ON r.id=s.review_id WHERE s.review_id=$1",
    )
    .bind(id)
    .fetch_optional(db)
    .await
    .map_err(internal)
}

pub(crate) async fn check_open_pair(
    conn: &mut PgConnection,
    target: &Repo,
    source_project: Uuid,
    source_branch: &str,
    target_branch: &str,
    exclude: Option<Uuid>,
) -> WebResult<()> {
    if lock_pair_open_review(
        conn,
        target,
        source_project,
        source_branch,
        target_branch,
        exclude,
    )
    .await?
    .is_some()
    {
        return Err(WebError(
            StatusCode::CONFLICT,
            "An open merge request already exists for these branches",
        ));
    }
    Ok(())
}

pub(crate) async fn lock_pair_open_review(
    conn: &mut PgConnection,
    target: &Repo,
    source_project: Uuid,
    source_branch: &str,
    target_branch: &str,
    exclude: Option<Uuid>,
) -> WebResult<Option<i64>> {
    // One reservation per source/target branch pair. Unrelated proposals can publish concurrently.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(jsonb_build_array($1::uuid,$2::text,$3::uuid,$4::text)::text,719))")
        .bind(source_project).bind(source_branch).bind(target.id).bind(target_branch).execute(&mut *conn).await.map_err(internal)?;
    let candidates: Vec<(Uuid, i64)> = sqlx::query_as("SELECT r.id,r.iid FROM reviews r LEFT JOIN review_sources s ON s.review_id=r.id
        WHERE coalesce(s.source_project_id,r.project_id)=$1 AND r.source_branch=$2 AND r.project_id=$3 AND r.target_branch=$4 AND NOT coalesce(s.detached,false) AND r.imported_state IS NULL AND r.id IS DISTINCT FROM $5 ORDER BY r.iid")
        .bind(source_project).bind(source_branch).bind(target.id).bind(target_branch).bind(exclude).fetch_all(conn).await.map_err(internal)?;
    for (id, iid) in candidates {
        if crate::reviews::object(target, &format!("refs/forge/closed/{id}"))
            .await?
            .is_none()
            && crate::reviews::object(target, &format!("refs/forge/merged/{id}/head"))
                .await?
                .is_none()
        {
            return Ok(Some(iid));
        }
    }
    Ok(None)
}

impl Source {
    fn path(&self, target: &Repo) -> WebResult<PathBuf> {
        Ok(target
            .path
            .parent()
            .ok_or_else(|| internal("missing repository root"))?
            .join(format!("{}.git", self.project)))
    }

    pub(crate) async fn permitted(&self, conn: &mut PgConnection, target: Uuid) -> WebResult<bool> {
        Ok(self.permission(conn, target, false).await?.is_some())
    }

    async fn permission(
        &self,
        conn: &mut PgConnection,
        target: Uuid,
        lock: bool,
    ) -> WebResult<Option<Permission>> {
        let eligible: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM project_access s
            WHERE s.actor=$1 AND s.id=$2 AND s.role IN ('writer','maintainer','owner')
              AND forge_repository_code_readable(s.id,s.actor)
              AND NOT EXISTS(SELECT FROM review_sources WHERE review_id=$4 AND detached)
              AND forge_same_fork_network(s.id,$3))",
        )
        .bind(&self.author)
        .bind(self.project)
        .bind(target)
        .bind(self.id)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
        if !eligible {
            return Ok(None);
        }
        project_contribution::access(conn, &self.author, target, lock).await
    }

    pub(crate) async fn gate(
        &self,
        conn: &mut PgConnection,
        target: Uuid,
    ) -> WebResult<Permission> {
        // Fork unlink, transfers and grant changes take this lock exclusively.
        sqlx::query("SELECT pg_advisory_xact_lock_shared(734902,1)")
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        self.permission(conn, target, true).await?.ok_or(WebError(
            StatusCode::CONFLICT,
            "Fork relationship or submitter access changed",
        ))
    }

    async fn head(&self, target: &Repo) -> WebResult<Option<String>> {
        let out = git()
            .arg("--git-dir")
            .arg(self.path(target)?)
            .args([
                "show-ref",
                "--verify",
                "--hash",
                "--",
                &format!("refs/heads/{}", self.branch),
            ])
            .output()
            .await
            .map_err(internal)?;
        Ok(out
            .status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned()))
    }

    pub(crate) async fn check_new(
        &self,
        conn: &mut PgConnection,
        target: &Repo,
        branch: &str,
    ) -> WebResult<()> {
        check_open_pair(conn, target, self.project, &self.branch, branch, self.id).await
    }

    pub(crate) async fn lock_reopen(
        &self,
        db: &PgPool,
        target: &Repo,
        target_branch: &str,
        source_head: &str,
    ) -> WebResult<(sqlx::Transaction<'static, sqlx::Postgres>, OwnedFd)> {
        let mut tx = db.begin().await.map_err(internal)?;
        self.gate(&mut tx, target.id).await?;
        let id = self.id.ok_or_else(missing)?;
        let locked = crate::reviews::lock_review(&mut tx, target.id, id).await?;
        if locked.target_branch != target_branch {
            return Err(conflict());
        }
        check_open_pair(
            &mut tx,
            target,
            self.project,
            &self.branch,
            target_branch,
            Some(id),
        )
        .await?;
        let guard = self.guard(target, source_head).await?;
        Ok((tx, guard))
    }

    pub(crate) async fn current(&self, db: &PgPool, target: &Repo, id: Uuid) -> WebResult<bool> {
        let allowed = {
            let mut conn = db.acquire().await.map_err(internal)?;
            self.permitted(&mut conn, target.id).await?
        };
        if !allowed {
            return Ok(false);
        }
        let head = self.head(target).await?;
        Ok(head.is_some() && head == crate::reviews::object(target, &reference(id)).await?)
    }

    pub(crate) async fn prepare(&self, target: &Repo) -> WebResult<Prepared> {
        let source = self.path(target)?;
        let root = source
            .parent()
            .ok_or_else(|| internal("missing repository root"))?;
        let stage = tempfile::Builder::new()
            .prefix("review-")
            .tempdir_in(root.join(crate::v4::forks::STAGING))
            .map_err(internal)?;
        self.head(target).await?.ok_or_else(missing)?;
        crate::import::copy_refs(&source, stage.path(), &self.branch, Some(&self.branch))
            .await
            .map_err(internal)?;
        let head = git()
            .arg("--git-dir")
            .arg(stage.path())
            .args(["rev-parse", "HEAD"])
            .output()
            .await
            .map_err(internal)?;
        if !head.status.success() {
            return Err(conflict());
        }
        let head = String::from_utf8_lossy(&head.stdout).trim().to_owned();
        tokio::task::spawn_blocking(move || {
            crate::lfs::import::copy_fork(&source, stage.path())?;
            Ok::<_, anyhow::Error>(Prepared { stage, head })
        })
        .await
        .map_err(internal)?
        .map_err(internal)
    }

    /// Hold the *actual source branch* at the submitted SHA until the caller drops this FD.
    /// Git aborts its prepared verify-only transaction on EOF, also after server exit.
    pub(crate) async fn guard(&self, target: &Repo, sha: &str) -> WebResult<OwnedFd> {
        let branch = format!("refs/heads/{}", self.branch);
        guard_refs(&self.path(target)?, &[(&branch, Some(sha))]).await
    }

    pub(crate) async fn refresh(&self, db: &PgPool, target: &Repo, id: Uuid) -> WebResult<()> {
        if self.initial_sha.is_some() {
            finish_initial(db, target, id).await?;
        }
        // Readers of the target retain submitted history. New source history requires
        // the author's continuing grant on that source branch and on this target.
        let allowed = {
            let mut conn = db.acquire().await.map_err(internal)?;
            self.permitted(&mut conn, target.id).await?
        };
        if !allowed {
            return Ok(());
        }
        let current = crate::reviews::object(target, &reference(id)).await?;
        if self
            .head(target)
            .await?
            .is_none_or(|head| Some(&head) == current.as_ref())
        {
            return Ok(());
        }
        let snapshot = self.prepare(target).await?;
        let mut tx = db.begin().await.map_err(internal)?;
        self.gate(&mut tx, target.id).await?;
        sqlx::query("SELECT FROM review_sources WHERE review_id=$1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
        if crate::reviews::object(target, &format!("refs/forge/merged/{id}/head"))
            .await?
            .is_none()
            && crate::reviews::object(target, &format!("refs/forge/closed/{id}"))
                .await?
                .is_none()
            && crate::reviews::object(target, &reference(id))
                .await?
                .as_ref()
                != Some(&snapshot.head)
        {
            let _guard = self.guard(target, &snapshot.head).await?;
            snapshot.publish(target, id).await?;
        }
        tx.commit().await.map_err(internal)
    }
}

pub(crate) async fn record_push(
    conn: &mut PgConnection,
    source: &Repo,
    branch: &str,
    head: &str,
    event: Uuid,
    at: DateTime<Utc>,
) -> WebResult<Vec<(Uuid, Uuid)>> {
    let rows: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT r.id,r.project_id,r.author FROM review_sources s
         JOIN reviews r ON r.id=s.review_id
         WHERE s.source_project_id=$1 AND r.source_branch=$2 AND r.created_at<=$3
           AND NOT s.detached AND s.initial_sha IS NULL AND r.imported_state IS NULL
         ORDER BY r.id",
    )
    .bind(source.id)
    .bind(branch)
    .bind(at)
    .fetch_all(&mut *conn)
    .await
    .map_err(internal)?;
    let root = source
        .path
        .parent()
        .ok_or_else(|| internal("missing storage root"))?;
    let location = url::Url::from_file_path(&source.path)
        .map_err(|_| internal("invalid source repository path"))?;
    let mut targets = Vec::new();
    for (review, project, author) in rows {
        let target = Repo::for_import(project, root.join(format!("{project}.git")), author.clone());
        let proposal = Source {
            id: Some(review),
            detached: false,
            initial_sha: None,
            project: source.id,
            author,
            branch: branch.into(),
        };
        match proposal.gate(conn, project).await {
            Ok(_) => {}
            Err(error) if error.0 == StatusCode::CONFLICT => continue,
            Err(error) => return Err(error),
        }
        let locked = match crate::reviews::lock_review(conn, project, review).await {
            Ok(review) => review,
            Err(error) if error.0 == StatusCode::NOT_FOUND => continue,
            Err(error) => return Err(error),
        };
        if crate::reviews::object(&target, &format!("refs/forge/closed/{review}"))
            .await?
            .is_some()
            || crate::reviews::object(&target, &format!("refs/forge/merged/{review}/head"))
                .await?
                .is_some()
        {
            continue;
        }
        let Some(base) =
            crate::reviews::object(&target, &format!("refs/heads/{}", locked.target_branch))
                .await?
        else {
            continue;
        };
        let from = crate::push_events::retained_head(event);
        let to = crate::reviews::versions::retained_head(review, event);
        crate::import::fetch_specs(
            &target.path,
            OsStr::new(location.as_str()),
            &[format!("+{from}:{to}")],
        )
        .await
        .map_err(internal)?;
        let tips = crate::reviews::Revisions {
            base,
            head: head.into(),
        };
        crate::reviews::versions::record(conn, &target, review, &tips, event, at).await?;
        targets.push((project, review));
    }
    Ok(targets)
}

/// Keep these server-generated refs at the observed values until the FD closes.
pub(crate) async fn guard_refs(
    path: &std::path::Path,
    refs: &[(&str, Option<&str>)],
) -> WebResult<OwnedFd> {
    let mut commands = String::from("start\n");
    for (reference, expected) in refs {
        commands.push_str("verify ");
        commands.push_str(reference);
        if let Some(sha) = expected {
            commands.push(' ');
            commands.push_str(sha);
        }
        commands.push('\n');
    }
    commands.push_str("prepare\n");
    let mut child = git()
        .kill_on_drop(false)
        .arg("--git-dir")
        .arg(path)
        .args(["update-ref", "--no-deref", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(internal)?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| internal("missing source guard input"))?;
    let mut output = BufReader::new(
        child
            .stdout
            .take()
            .ok_or_else(|| internal("missing source guard status"))?,
    )
    .lines();
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    input
        .write_all(commands.as_bytes())
        .await
        .map_err(internal)?;
    let prepared = tokio::time::timeout(Duration::from_secs(8), async {
        Ok::<_, std::io::Error>(
            output.next_line().await?.as_deref() == Some("start: ok")
                && output.next_line().await?.as_deref() == Some("prepare: ok"),
        )
    })
    .await
    .map_err(|_| conflict())?
    .map_err(internal)?;
    if !prepared {
        return Err(conflict());
    }
    input.into_owned_fd().map_err(internal)
}

pub(crate) struct Prepared {
    stage: tempfile::TempDir,
    pub head: String,
}
impl Prepared {
    pub(crate) fn park(self, target: &Repo, id: Uuid) -> WebResult<()> {
        let root = target
            .path
            .parent()
            .ok_or_else(|| internal("missing storage root"))?;
        let dest = pending(root, id);
        std::fs::rename(self.stage.path(), &dest).map_err(internal)?;
        std::fs::File::open(root.join(crate::v4::forks::STAGING))
            .and_then(|f| f.sync_all())
            .map_err(internal)
    }

    pub(crate) async fn publish(self, target: &Repo, id: Uuid) -> WebResult<()> {
        install(self.stage, target, id, &self.head).await
    }
}

pub(crate) fn pending(storage: &std::path::Path, id: Uuid) -> PathBuf {
    storage
        .join(crate::v4::forks::STAGING)
        .join(format!("pending-review-{id}"))
}

async fn install<P: AsRef<std::path::Path> + Send + 'static>(
    stage: P,
    target: &Repo,
    id: Uuid,
    head: &str,
) -> WebResult<()> {
    let repo = target.path.clone();
    let stage = tokio::task::spawn_blocking(move || {
        crate::lfs::import::publish_staged(stage.as_ref(), &repo)?;
        Ok::<_, anyhow::Error>(stage)
    })
    .await
    .map_err(internal)?
    .map_err(internal)?;
    let url =
        url::Url::from_file_path(stage.as_ref()).map_err(|_| internal("invalid staging path"))?;
    crate::import::fetch_specs(
        &target.path,
        OsStr::new(url.as_str()),
        &[format!("+{head}:{}", reference(id))],
    )
    .await
    .map_err(internal)
}

async fn record_diff(
    conn: &mut PgConnection,
    target: &Repo,
    review: Uuid,
    branch: &str,
    head: String,
) -> WebResult<()> {
    if let Some(base) = crate::reviews::object(target, &format!("refs/heads/{branch}")).await? {
        let recorded: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM review_diff_versions v
             JOIN gitlab_review_external_diffs e ON e.version_id=v.id
             WHERE v.review_id=$1 AND v.start_commit_sha=$2 AND v.head_commit_sha=$3)",
        )
        .bind(review)
        .bind(&base)
        .bind(&head)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)?;
        if recorded {
            return Ok(());
        }
        let tips = crate::reviews::Revisions { base, head };
        crate::reviews::versions::publish(conn, target, review, &tips).await?;
    }
    Ok(())
}

pub(crate) async fn finish_initial(db: &PgPool, target: &Repo, id: Uuid) -> WebResult<()> {
    complete_initial(db, target, id, None).await
}

pub(crate) async fn finish_initial_event(
    app: &crate::App,
    target: &Repo,
    id: Uuid,
) -> WebResult<()> {
    complete_initial(&app.db, target, id, Some(app)).await
}

async fn complete_initial(
    db: &PgPool,
    target: &Repo,
    id: Uuid,
    app: Option<&crate::App>,
) -> WebResult<()> {
    let mut tx = db.begin().await.map_err(internal)?;
    let head: Option<String> =
        sqlx::query_scalar("SELECT initial_sha FROM review_sources WHERE review_id=$1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    let parked = if let Some(head) = head {
        let parked = pending(
            target
                .path
                .parent()
                .ok_or_else(|| internal("missing storage root"))?,
            id,
        );
        install(parked.clone(), target, id, &head).await?;
        let branch: String = sqlx::query_scalar("SELECT target_branch FROM reviews WHERE id=$1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
        record_diff(&mut tx, target, id, &branch, head.clone()).await?;
        crate::v4::merge_request_pipeline::enqueue_automatic(&mut tx, target.id, id, &head).await?;
        sqlx::query("UPDATE review_sources SET initial_sha=NULL WHERE review_id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        Some(parked)
    } else {
        None
    };
    if let Some(app) = app {
        let author: Option<String> = sqlx::query_scalar(
            "SELECT author FROM reviews WHERE id=$1 AND NOT EXISTS(SELECT FROM gitlab_review_imports i WHERE i.review_id=$1)",
        ).bind(id).fetch_optional(&mut *tx).await.map_err(internal)?;
        if let Some(author) = author {
            crate::reviews::webhook::enqueue(
                app,
                &mut tx,
                target,
                id,
                &author,
                crate::reviews::webhook::Change::Open,
            )
            .await?;
        }
    }
    tx.commit().await.map_err(internal)?;
    if let Some(parked) = parked {
        // The DB commit owns the ref now. Startup also clears a leftover staging directory.
        tokio::fs::remove_dir_all(parked).await.map_err(internal)?;
    }
    Ok(())
}

pub(crate) async fn recover(app: &crate::App) -> anyhow::Result<()> {
    let pending: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT s.review_id,r.project_id,r.author FROM review_sources s
        JOIN reviews r ON r.id=s.review_id WHERE s.initial_sha IS NOT NULL",
    )
    .fetch_all(&app.db)
    .await?;
    for (id, project, author) in pending {
        let target = Repo::for_import(project, app.repos.join(format!("{project}.git")), author);
        finish_initial_event(app, &target, id)
            .await
            .map_err(|e| anyhow::anyhow!("recover initial review {id}: {}", e.1))?;
    }
    // Serve owns the exclusive storage lock and has not accepted requests yet.
    for entry in std::fs::read_dir(app.repos.join(crate::v4::forks::STAGING))? {
        let e = entry?;
        if e.file_type()?.is_dir()
            && e.file_name()
                .to_string_lossy()
                .strip_prefix("pending-review-")
                .and_then(|s| Uuid::parse_str(s).ok())
                .is_some()
        {
            std::fs::remove_dir_all(e.path())?;
        }
    }
    Ok(())
}

pub(crate) fn inherit_guard(command: &mut tokio::process::Command, fd: OwnedFd) {
    // SAFETY: fcntl is async-signal-safe. Keeping the pipe in the actual target
    // writer preserves the source guard if the server exits during publication.
    unsafe {
        command.pre_exec(move || {
            rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::empty()).map_err(Into::into)
        });
    }
}
