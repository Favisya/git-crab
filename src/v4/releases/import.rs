use super::{assets, refs, reviews};
use crate::{
    access::WebError,
    import_export::{self, fingerprint, read_rows, records},
    import_outcomes::{Ledger, OUTSIDE_PROJECT, Object, Receipt, Skips, Target},
    repository::Repo,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(clap::Args)]
pub(crate) struct ReleaseImportOptions {
    #[command(flatten)]
    project: import_export::Options,
    /// TSV mapping non-null source author IDs to existing local usernames.
    #[arg(long)]
    users: PathBuf,
    #[arg(long, env = "FORGE_REPOS", default_value = "./repositories")]
    repos: PathBuf,
    /// Check the complete batch without publishing metadata or Git refs.
    #[arg(long)]
    dry_run: bool,
}
impl ReleaseImportOptions {
    pub(crate) fn read_only(&self) -> bool {
        self.dry_run
    }
}

#[derive(Deserialize)]
struct Row {
    tag: String,
    name: Option<String>,
    description: Option<String>,
    sha: Option<String>,
    author_id: Option<i64>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    released_at: Option<DateTime<Utc>>,
    #[serde(default)]
    links: Vec<Value>,
    #[serde(default)]
    milestone_releases: Vec<Relation>,
}
#[derive(Deserialize)]
struct Relation {
    milestone_id: Option<i64>,
    milestone: Option<Milestone>,
}
#[derive(Deserialize)]
struct Milestone {
    id: i64,
    project_id: Option<i64>,
    group_id: Option<i64>,
}
#[derive(Serialize)]
struct Record {
    tag: String,
    name: String,
    description: String,
    sha: Option<String>,
    author_id: Option<i64>,
    author: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    released_at: DateTime<Utc>,
    assets: assets::NewAssets,
    milestones: BTreeSet<i64>,
}
struct Batch {
    records: BTreeMap<String, Record>,
    skips: Skips,
}
fn api(e: WebError) -> anyhow::Error {
    anyhow::anyhow!("{}", e.1)
}
fn milestone_link(tag: &str, milestone: i64) -> String {
    format!("{tag}:milestone:{milestone}")
}

fn read(path: &Path, users: &Path, source: i64) -> Result<Batch> {
    #[derive(Deserialize)]
    struct Scope {
        tag: Option<String>,
        project_id: Option<i64>,
    }
    let users = records::users(users)?;
    let mut batch = Batch {
        records: BTreeMap::new(),
        skips: Skips::default(),
    };
    read_rows(path, |line, _| {
        let scope: Scope = serde_json::from_slice(line)?;
        if scope.project_id != Some(source) {
            batch
                .skips
                .skip(Object::Releases, scope.tag, OUTSIDE_PROJECT);
            return Ok(());
        }
        let r: Row = serde_json::from_slice(line)?;
        let name = r.name.unwrap_or_else(|| r.tag.clone());
        let description = r.description.unwrap_or_default();
        super::issues::validate_text(&name, 255, true).map_err(api)?;
        super::issues::validate_text(&description, 65536, false).map_err(api)?;
        let sha = r
            .sha
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        ensure!(
            sha.as_ref()
                .is_none_or(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())),
            "invalid source commit for release {}",
            r.tag
        );
        ensure!(
            r.updated_at >= r.created_at,
            "release update precedes creation"
        );
        let author = r
            .author_id
            .map(|id| records::actor(&users, id).map(|v| v.username))
            .transpose()?;
        let mut links = Vec::new();
        for v in r.links {
            let kind = match v.get("link_type") {
                None | Some(Value::Null) => "other",
                Some(Value::Number(n)) => match n.as_i64() {
                    Some(0) => "other",
                    Some(1) => "runbook",
                    Some(2) => "package",
                    Some(3) => "image",
                    _ => anyhow::bail!("invalid source link type"),
                },
                Some(Value::String(s)) => s.as_str(),
                _ => anyhow::bail!("invalid source link type"),
            };
            links.push(serde_json::from_value(
                json!({"name":v["name"],"url":v["url"],"link_type":kind,
                "direct_asset_path":v.get("direct_asset_path").or(v.get("filepath"))}),
            )?);
        }
        let assets = assets::NewAssets { links };
        assets.validate().map_err(api)?;
        let mut milestones = BTreeSet::new();
        for rel in r.milestone_releases {
            let id = if let Some(m) = rel.milestone {
                if m.group_id.is_some() || m.project_id != Some(source) {
                    let source_id = milestone_link(&r.tag, m.id);
                    batch
                        .skips
                        .skip(Object::ReleaseLinks, Some(source_id), OUTSIDE_PROJECT);
                    continue;
                }
                ensure!(
                    rel.milestone_id.is_none_or(|i| i == m.id),
                    "conflicting source milestone ids"
                );
                m.id
            } else {
                rel.milestone_id.context("missing source milestone id")?
            };
            ensure!(id > 0, "invalid source milestone id");
            milestones.insert(id);
        }
        let tag = r.tag;
        let value = Record {
            tag: tag.clone(),
            name,
            description,
            sha,
            author_id: r.author_id,
            author,
            created_at: r.created_at,
            updated_at: r.updated_at,
            released_at: r.released_at.unwrap_or(r.created_at),
            assets,
            milestones,
        };
        ensure!(
            batch.records.insert(tag.clone(), value).is_none(),
            "duplicate source release tag {tag}"
        );
        Ok(())
    })?;
    Ok(batch)
}
struct Prepared<'a> {
    data: &'a Record,
    id: Uuid,
    digest: Vec<u8>,
    sha: String,
    oid: String,
    verify: Option<(String, String)>,
    milestones: Vec<i64>,
}
async fn prepare<'a>(
    db: &mut PgConnection,
    repo: &Repo,
    source: i64,
    record: &'a Record,
) -> Result<Option<Prepared<'a>>> {
    let digest = fingerprint(record)?;
    let previous:Option<Vec<u8>>=sqlx::query_scalar("SELECT fingerprint FROM gitlab_release_imports WHERE target_project=$1 AND source_project=$2 AND source_tag=$3")
        .bind(repo.id).bind(source).bind(&record.tag).fetch_optional(&mut *db).await?;
    if let Some(old) = previous {
        ensure!(
            old == digest,
            "source release {} or its user mapping changed since import",
            record.tag
        );
        return Ok(None);
    }
    let full = refs::write::new_name(repo, "refs/tags/", &record.tag)
        .await
        .map_err(api)?;
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM project_releases WHERE project_id=$1 AND tag_name=$2)",
    )
    .bind(repo.id)
    .bind(&record.tag)
    .fetch_one(&mut *db)
    .await?;
    ensure!(!exists, "a local release already owns tag {}", record.tag);
    if let Some(user) = &record.author {
        let account = sqlx::query("SELECT username FROM accounts WHERE username=$1 FOR KEY SHARE")
            .bind(user)
            .fetch_optional(&mut *db)
            .await?;
        ensure!(account.is_some(), "mapped account {user} does not exist");
    }
    let public = reviews::object(repo, &full).await.map_err(api)?;
    let tip = if let Some(ref oid) = public {
        repo.output(
            &["rev-parse", "--verify", &format!("{oid}^{{commit}}")],
            128,
        )
        .await
        .map_err(api)?
        .map(|s| String::from_utf8_lossy(&s).trim().to_owned())
    } else {
        None
    };
    let sha = if let Some(sha) = &record.sha {
        let kind = repo
            .output(&["cat-file", "-t", sha], 64)
            .await
            .map_err(api)?;
        ensure!(
            kind.as_deref() == Some(b"commit\n"),
            "release {} references unavailable commit {sha}",
            record.tag
        );
        sha.clone()
    } else {
        tip.clone().with_context(|| {
            format!(
                "release {} has neither a saved SHA nor a commit tag",
                record.tag
            )
        })?
    };
    // Explicit exported SHAs are historical. A public tag may now name a different commit.
    let oid = if tip.as_ref() == Some(&sha) {
        public.clone().unwrap_or_else(|| sha.clone())
    } else {
        sha.clone()
    };
    let verify = if record.sha.is_none() {
        Some((full, public.context("source tag disappeared")?))
    } else {
        None
    };
    let mut milestones = Vec::new();
    for source_id in &record.milestones {
        let mapped:Option<i64>=sqlx::query_scalar("SELECT m.id FROM gitlab_milestone_imports i JOIN project_milestones m ON m.id=i.milestone_id AND m.project_id=i.target_project WHERE i.target_project=$1 AND i.source_project=$2 AND i.source_milestone=$3 FOR KEY SHARE OF m")
            .bind(repo.id).bind(source).bind(source_id).fetch_optional(&mut *db).await?;
        milestones.push(mapped.with_context(|| {
            format!("import project milestone {source_id} before this release")
        })?);
    }
    Ok(Some(Prepared {
        data: record,
        id: Uuid::new_v4(),
        digest,
        sha,
        oid,
        verify,
        milestones,
    }))
}
pub(crate) async fn run(pool: &PgPool, options: ReleaseImportOptions) -> Result<()> {
    let batch = read(
        &options.project.source,
        &options.users,
        options.project.source_project,
    )?;
    let root = options
        .repos
        .canonicalize()
        .context("repository storage not found")?;
    // A preview stages nothing, so it needs neither the directory nor its lock.
    let stage_guard = if options.dry_run {
        None
    } else {
        Some(crate::v4::forks::share_staging(&root)?)
    };
    let mut tx = pool.begin().await?;
    let project = options.project.target(&mut tx).await?;
    let repo = Repo::for_import(
        project,
        root.join(format!("{project}.git")),
        options.project.owner.clone(),
    );
    let policy = File::open(&repo.path)?;
    policy
        .try_lock_shared()
        .context("repository policy is changing; retry import")?;
    let source = options.project.source_project;
    let mut plans = Vec::new();
    for record in batch.records.values() {
        if let Some(plan) = prepare(&mut tx, &repo, source, record).await? {
            plans.push(plan);
        }
    }
    let n = plans.len();
    let existing = batch.records.len() - n;
    if let Some(stage_guard) = &stage_guard
        && n != 0
    {
        let ids: Vec<_> = plans.iter().map(|p| p.id).collect();
        let mut refs = String::from("start\n");
        for plan in &plans {
            let r = plan.data;
            sqlx::query("INSERT INTO project_releases(id,project_id,tag_name,name,description,author,commit_sha,created_at,updated_at,released_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)")
                .bind(plan.id).bind(project).bind(&r.tag).bind(&r.name).bind(&r.description).bind(&r.author).bind(&plan.sha).bind(r.created_at).bind(r.updated_at).bind(r.released_at).execute(&mut *tx).await?;
            for link in &r.assets.links {
                assets::insert(&mut tx, plan.id, link).await.map_err(api)?;
            }
            assets::set_milestones(&mut tx, project, plan.id, Some(plan.milestones.clone()))
                .await
                .map_err(api)?;
            sqlx::query("INSERT INTO gitlab_release_imports(target_project,source_project,source_tag,release_id,fingerprint) VALUES($1,$2,$3,$4,$5)")
                .bind(project).bind(source).bind(&r.tag).bind(plan.id).bind(&plan.digest).execute(&mut *tx).await?;
            if let Some((name, oid)) = &plan.verify {
                refs.push_str(&format!("verify {name} {oid}\n"));
            }
            refs.push_str(&format!(
                "create refs/forge/releases/{} {}\n",
                plan.id, plan.oid
            ));
        }
        refs.push_str("prepare\ncommit\n");
        sqlx::query(
            "INSERT INTO release_pin_journal(project_id,release_id) SELECT $1,unnest($2::uuid[])",
        )
        .bind(project)
        .bind(&ids)
        .execute(pool)
        .await?;
        let result: Result<()> = async {
            sqlx::query("DELETE FROM release_pin_journal WHERE release_id=ANY($1)")
                .bind(&ids)
                .execute(&mut *tx)
                .await?;
            let command = reviews::git_with_locks([stage_guard.try_clone()?, policy.try_clone()?]);
            ensure!(
                reviews::run_ref_transaction(&repo, &refs, command)
                    .await
                    .map_err(api)?,
                "release references changed during import"
            );
            tx.commit().await?;
            Ok(())
        }
        .await;
        if result.is_err() {
            for id in ids {
                if let Err(e) = super::finish(pool, &repo, id).await {
                    eprintln!("Release {id}: pin cleanup deferred: {}", e.1);
                }
            }
        }
        result?;
    } else {
        tx.rollback().await?;
    }
    println!(
        "{n} releases {}, {existing} previously imported, {} outside the selected project, {} external milestone relations skipped",
        if options.dry_run { "ready" } else { "imported" },
        batch.skips.count(Object::Releases),
        batch.skips.count(Object::ReleaseLinks)
    );
    Ok(())
}

/// Record types stored in `releases.ndjson`.
pub(crate) const OBJECTS: &[Object] = &[Object::Releases, Object::ReleaseLinks];

/// Compare exported releases, their asset links and milestones with the live target.
pub(crate) async fn reconcile(
    db: &mut PgConnection,
    target: Uuid,
    project: i64,
    source: &Path,
    users: &Path,
    ledger: &mut Ledger,
) -> Result<()> {
    #[derive(sqlx::FromRow)]
    struct Live {
        source_tag: String,
        fingerprint: Vec<u8>,
        id: Option<Uuid>,
        tag_name: Option<String>,
        name: Option<String>,
        description: Option<String>,
        author: Option<String>,
        commit_sha: Option<String>,
        released_at: Option<DateTime<Utc>>,
        assets: sqlx::types::Json<Vec<assets::StoredLink>>,
        /// `None` stands for a milestone that did not come from the source project.
        milestones: Vec<Option<i64>>,
    }
    impl Live {
        fn asset(&self, name: &str) -> Option<&assets::StoredLink> {
            self.assets.iter().find(|asset| asset.name == name)
        }

        /// Whether every live link comes from the source release.
        fn has_only_links_of(&self, record: &Record) -> bool {
            self.assets
                .iter()
                .all(|asset| record.assets.named().any(|(name, _)| name == asset.name))
                && self
                    .milestones
                    .iter()
                    .all(|id| id.is_some_and(|id| record.milestones.contains(&id)))
        }
    }
    let Some(batch) = ledger.accept(OBJECTS, read(source, users, project)) else {
        return Ok(());
    };
    ledger.add_skips(batch.skips);
    let rows: Vec<Live> = sqlx::query_as(
        "SELECT i.source_tag,i.fingerprint,r.id,r.tag_name,r.name,r.description,r.author,r.commit_sha,
                r.released_at,
                (SELECT coalesce(json_agg(json_build_object('name',l.name,'url',l.url,
                        'link_type',l.link_type,'filepath',l.filepath)),'[]')
                 FROM release_links l WHERE l.release_id=r.id) AS assets,
                ARRAY(SELECT x.source_milestone FROM release_milestones m
                      LEFT JOIN gitlab_milestone_imports x ON x.milestone_id=m.milestone_id
                       AND x.target_project=i.target_project AND x.source_project=i.source_project
                      WHERE m.release_id=r.id) AS milestones
         FROM gitlab_release_imports i
         LEFT JOIN project_releases r ON r.id=i.release_id AND r.project_id=i.target_project
         WHERE i.target_project=$1 AND i.source_project=$2",
    )
    .bind(target)
    .bind(project)
    .fetch_all(db)
    .await?;
    let rows: BTreeMap<_, _> = rows
        .into_iter()
        .map(|row| (row.source_tag.clone(), row))
        .collect();
    for (tag, record) in &batch.records {
        let digest = fingerprint(record)?;
        let row = rows.get(tag);
        let live_target = row.and_then(|row| row.id).map(|id| Target::new(id, None));
        let receipt = row.map(|row| Receipt {
            source_matches: row.fingerprint == digest,
            live: live_target.clone().map(|target| {
                let matches = row.tag_name.as_ref() == Some(tag)
                    && row.name.as_ref() == Some(&record.name)
                    && row.description.as_ref() == Some(&record.description)
                    && row.author == record.author
                    && record
                        .sha
                        .as_ref()
                        .is_none_or(|sha| row.commit_sha.as_ref() == Some(sha))
                    && row.released_at == Some(record.released_at)
                    && row.has_only_links_of(record);
                (target, matches)
            }),
        });
        ledger.record(Object::Releases, tag, Some(&digest), receipt);
        // Links are written with the release, so a missing one was removed later.
        let mut link = |source_id: String, matches: Option<bool>| {
            let receipt = row.map(|_| Receipt {
                source_matches: true,
                live: live_target.clone().zip(matches),
            });
            ledger.record(Object::ReleaseLinks, source_id, None, receipt);
        };
        for (name, asset) in record.assets.named() {
            let live = row.and_then(|row| row.asset(name));
            link(
                format!("{tag}:asset:{name}"),
                live.map(|live| asset.matches(live)),
            );
        }
        for milestone in &record.milestones {
            let live = row.is_some_and(|row| row.milestones.contains(&Some(*milestone)));
            link(milestone_link(tag, *milestone), live.then_some(true));
        }
    }
    Ok(())
}
