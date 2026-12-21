use crate::{import_forks::ProjectMap, repository::Repo, review_sources};
use anyhow::{Context, Result, ensure};
use sqlx::{PgConnection, PgPool};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    fs::File,
    path::{Path, PathBuf},
};
use tempfile::TempDir;
use uuid::Uuid;

/// Where proposal copies live until the import publishes or drops them.
enum Staging {
    /// The lock keeps server startup from removing copies that are still in use.
    Shared { _lock: File },
    /// A preview keeps its copies outside the repository storage.
    Preview(TempDir),
}

impl Staging {
    fn open(root: &Path, preview: bool) -> Result<Self> {
        if preview {
            return Ok(Self::Preview(crate::preview::workspace(&[root])?));
        }
        Ok(Self::Shared {
            _lock: crate::v4::forks::share_staging(root)?,
        })
    }

    fn directory(&self) -> Option<&Path> {
        match self {
            Self::Shared { .. } => None,
            Self::Preview(directory) => Some(directory.path()),
        }
    }
}

pub(super) struct ForkImports<'a> {
    root: PathBuf,
    actor: &'a str,
    ids: BTreeMap<i64, Uuid>,
    locks: BTreeMap<Uuid, File>,
    staging: Staging,
}

impl<'a> ForkImports<'a> {
    pub(super) async fn open(
        conn: &mut PgConnection,
        mapping: &ProjectMap,
        actor: &'a str,
        root: &Path,
        preview: bool,
    ) -> Result<Self> {
        let root = root
            .canonicalize()
            .context("open fork repository root; check --repos")?;
        let staging = Staging::open(&root, preview)?;
        sqlx::query("SELECT pg_advisory_xact_lock_shared(734902,1)")
            .execute(&mut *conn)
            .await?;
        let ids = mapping.resolve(conn).await?;
        Ok(Self {
            root,
            actor,
            ids,
            locks: BTreeMap::new(),
            staging,
        })
    }

    /// Scratch space that replaces the shared staging area, if this is a preview.
    pub(super) fn scratch(&self) -> Option<&Path> {
        self.staging.directory()
    }

    pub(super) async fn verify_target(
        &self,
        conn: &mut PgConnection,
        original: i64,
        target: Uuid,
    ) -> Result<()> {
        ensure!(
            self.ids.get(&original) == Some(&target),
            "the target project mapping does not match --owner and --name"
        );
        let owner: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM project_access WHERE id=$1 AND actor=$2 AND role='owner')",
        )
        .bind(target)
        .bind(self.actor)
        .fetch_one(conn)
        .await?;
        ensure!(
            owner,
            "fork review import requires Owner access to the target project"
        );
        Ok(())
    }
    pub(super) async fn source(&self, conn: &mut PgConnection, original: i64) -> Result<Repo> {
        let id = self.ids[&original];
        let allowed: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM project_access WHERE id=$1 AND actor=$2)",
        )
        .bind(id)
        .bind(self.actor)
        .fetch_one(conn)
        .await?;
        ensure!(
            allowed,
            "fork review import requires read access to the mapped source project {original}"
        );
        Ok(Repo::for_import(
            id,
            self.root.join(format!("{id}.git")),
            self.actor.to_owned(),
        )
        .staged_in(self.scratch()))
    }
    pub(super) async fn lock_source(
        &mut self,
        conn: &mut PgConnection,
        source: &Repo,
        target: Uuid,
    ) -> Result<()> {
        let same: bool = sqlx::query_scalar("SELECT forge_same_fork_network($1,$2)")
            .bind(source.id)
            .bind(target)
            .fetch_one(conn)
            .await?;
        ensure!(
            same,
            "mapped source and target must be in the same fork network"
        );
        // The target and source directory locks exclude ordinary receive-pack and ref writes.
        if let Entry::Vacant(slot) = self.locks.entry(source.id) {
            let lock = File::open(&source.path).context("open fork repository")?;
            lock.try_lock()
                .context("fork repository is busy; retry the import")?;
            slot.insert(lock);
        }
        Ok(())
    }
}

pub(super) async fn prepare(
    conn: &mut PgConnection,
    target: &Repo,
    project: Uuid,
    r: &super::Review,
) -> Result<review_sources::Prepared> {
    let src = review_sources::Source {
        id: None,
        detached: false,
        initial_sha: None,
        project,
        author: r.author.username.clone(),
        branch: r.source_branch.clone(),
    };
    ensure!(
        src.permitted(conn, target.id)
            .await
            .map_err(|e| anyhow::anyhow!(e.1))?,
        "mapped author lacks current submission rights for this open fork request"
    );
    src.check_new(conn, target, &r.target_branch)
        .await
        .map_err(|e| anyhow::anyhow!(e.1))?;
    let snapshot = src
        .prepare(target)
        .await
        .map_err(|e| anyhow::anyhow!("prepare fork proposal: {}", e.1))?;
    ensure!(
        snapshot.head == r.source_sha,
        "source branch differs from the exported SHA"
    );
    Ok(snapshot)
}

pub(super) async fn finish(db: &PgPool, target: &Repo, ids: Vec<Uuid>) -> Result<()> {
    for id in ids {
        review_sources::finish_initial(db, target, id)
            .await
            .map_err(|e| anyhow::anyhow!("finish initial fork review {id}: {}", e.1))?;
    }
    Ok(())
}
