//! Runs the existing importers in dependency order against an offline target.
//! It never changes visibility, DNS or traffic.

mod checkpoint;
mod source;
mod steps;

use crate::{
    Command, import_forks::ProjectMap, import_inventory, import_outcomes::Action, run_import,
};
use anyhow::{Context, Result, bail, ensure};
use checkpoint::Checkpoints;
use serde::Serialize;
use source::{Project, Source};
use sqlx::PgPool;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    io::Write,
    path::PathBuf,
};
use steps::{Stage, Step, Subject};
use tempfile::TempDir;
use uuid::Uuid;

#[derive(clap::Args)]
pub(crate) struct Options {
    /// Manifest written by plan-migration.
    #[arg(long)]
    manifest: PathBuf,
    /// SHA-256 of the manifest that you reviewed.
    #[arg(long)]
    approved_sha256: String,
    /// Snapshot directory that contains the files listed in the manifest.
    #[arg(long)]
    snapshot: PathBuf,
    /// Local account that owns imported top-level groups and applies their project imports.
    #[arg(long)]
    group_owner: Option<String>,
    #[arg(long, env = "FORGE_REPOS", default_value = "./repositories")]
    repos: PathBuf,
    /// Print the steps without opening the target.
    #[arg(long)]
    plan: bool,
    /// New private JSON file with the result of each step and the remaining work.
    #[arg(long, required_unless_present = "plan")]
    report: Option<PathBuf>,
}

impl Options {
    pub(crate) fn plan_only(&self) -> bool {
        self.plan
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Progress {
    /// Completed by an earlier run and unchanged since.
    Resumed,
    Completed,
    Failed,
    Pending,
}

#[derive(Serialize)]
struct StepReport {
    #[serde(flatten)]
    step: Step,
    progress: Progress,
}

#[derive(Serialize)]
struct ProjectReport {
    source_project: i64,
    target_path: String,
    verified: bool,
    remaining: Vec<steps::Remaining>,
}

#[derive(Serialize)]
struct Report {
    format_version: u32,
    manifest_sha256: String,
    /// `verified` allows a cutover rehearsal once nothing remains. This command never starts one.
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    steps: Vec<StepReport>,
    projects: Vec<ProjectReport>,
}

/// Print the order of work. Reads the manifest only.
pub(crate) fn plan(options: &Options) -> Result<()> {
    let source = Source::read(
        &options.manifest,
        &options.approved_sha256,
        &options.snapshot,
    )?;
    println!("{}", serde_json::to_string_pretty(&steps::order(&source))?);
    Ok(())
}

pub(crate) async fn run(db: &PgPool, options: Options) -> Result<()> {
    let source = Source::read(
        &options.manifest,
        &options.approved_sha256,
        &options.snapshot,
    )?;
    let report_path = options
        .report
        .as_deref()
        .context("name a new report file")?;
    ensure!(
        !report_path.try_exists()?,
        "the report file already exists; choose a new name"
    );
    fs::create_dir_all(&options.repos)?;
    let storage = options.repos.canonicalize()?;
    let mut run = Run {
        checkpoints: Checkpoints::open(db, &source.instance, &source.manifest_sha256, &storage)
            .await?,
        db,
        source: &source,
        storage,
        manifest: options.manifest.canonicalize()?,
        group_owner: options.group_owner.as_deref(),
        scratch: tempfile::tempdir()?,
        progress: steps::order(&source)
            .into_iter()
            .map(|step| StepReport {
                step,
                progress: Progress::Pending,
            })
            .collect(),
        verified: BTreeSet::new(),
    };
    let result = run.execute().await;
    let report = run.report(result.as_ref().err());
    let mut content = serde_json::to_vec_pretty(&report)?;
    content.push(b'\n');
    crate::migration_plan::write_private(report_path, &content)?;
    println!("Migration status: {}", report.status);
    result
}

struct Run<'a> {
    db: &'a PgPool,
    source: &'a Source,
    checkpoints: Checkpoints<'a>,
    storage: PathBuf,
    manifest: PathBuf,
    group_owner: Option<&'a str>,
    /// Generated identity maps. They hold no input that the manifest does not cover.
    scratch: TempDir,
    progress: Vec<StepReport>,
    verified: BTreeSet<i64>,
}

/// Command-line arguments of an importer. Reusing its interface keeps its validation.
struct Arguments(Vec<OsString>);

impl Arguments {
    fn new(command: &str) -> Self {
        Self(vec!["gitcrab".into(), command.into()])
    }

    fn option(mut self, name: &str, value: impl Into<OsString>) -> Self {
        self.0.push(name.into());
        self.0.push(value.into());
        self
    }

    fn flag(mut self, name: &str) -> Self {
        self.0.push(name.into());
        self
    }

    fn parse(self) -> Result<Command> {
        Command::from_arguments(self.0)
    }
}

/// What a finished stage leaves for its checkpoint.
struct Finished {
    input_sha256: String,
    result_sha256: Option<String>,
}

impl Run<'_> {
    async fn execute(&mut self) -> Result<()> {
        self.check_resume().await?;
        for index in 0..self.progress.len() {
            let step = self.progress[index].step;
            if self.checkpoints.get(step).is_some() {
                self.progress[index].progress = Progress::Resumed;
                continue;
            }
            let name = format!("{} {}", step.subject.key(), step.stage.name());
            println!("Running {name}");
            match self.stage(step).await {
                Ok(done) => {
                    self.checkpoints
                        .complete(step, done.input_sha256, done.result_sha256)
                        .await?;
                    self.progress[index].progress = Progress::Completed;
                }
                Err(error) => {
                    self.progress[index].progress = Progress::Failed;
                    return Err(error.context(format!("{name} failed; fix the cause and resume")));
                }
            }
        }
        for project in self.source.projects.values() {
            self.verify(project).await.with_context(|| {
                format!("verification of project {} failed", project.source_project)
            })?;
            self.verified.insert(project.source_project);
        }
        Ok(())
    }

    /// Refuse to build on files or rows that changed after their stage finished.
    async fn check_resume(&self) -> Result<()> {
        for report in &self.progress {
            let Some(done) = self.checkpoints.get(report.step) else {
                continue;
            };
            let input = self.input(report.step)?;
            ensure!(
                done.input_sha256 == input,
                "the input of {} {} changed since it was imported",
                report.step.subject.key(),
                report.step.stage.name()
            );
        }
        for project in self.source.projects.values() {
            let step = Step {
                subject: Subject::Project(project.source_project),
                stage: Stage::Repository,
            };
            if let Some(done) = self.checkpoints.get(step) {
                let snapshot = done
                    .result_sha256
                    .as_deref()
                    .context("repository checkpoint has no snapshot digest")?;
                self.check_repository(project, snapshot).await?;
                self.check_drift(project).await?;
            }
        }
        Ok(())
    }

    async fn check_repository(&self, project: &Project, snapshot: &str) -> Result<()> {
        let command = self
            .repository(project)?
            .flag("--verify-target")
            .option("--expect-snapshot", snapshot)
            .parse()?;
        run_import(self.db, command).await.with_context(|| {
            format!(
                "the repository of project {} changed since it was imported",
                project.source_project
            )
        })
    }

    /// Records may still be absent. Edited or deleted ones mean that somebody used the target.
    async fn check_drift(&self, project: &Project) -> Result<()> {
        let id = project.source_project;
        let users = self.users().await?;
        let projects = ProjectMap::read(&self.project_map()?)?;
        let source = import_inventory::strict::Source {
            directory: &self.source.directory(&steps::tree(id))?.path,
            project: id,
            users: &users,
            projects: Some(&projects),
        };
        let mut conn = self.db.acquire().await?;
        let target: Uuid = sqlx::query_scalar("SELECT id FROM projects WHERE api_id=$1 AND ready")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?
            .with_context(|| format!("imported project {id} is gone"))?;
        let ledger = source.reconcile(&mut conn, target).await?;
        for (object, summary) in ledger.summaries() {
            for action in [Action::Changed, Action::LocallyDeleted] {
                let count: usize = summary
                    .outcomes
                    .get(&action)
                    .map_or(0, |reasons| reasons.values().sum());
                ensure!(
                    count == 0,
                    "{count} {object:?} records of project {id} are {action:?} on the target since \
                     the import; restore them or start again on a clean target"
                );
            }
        }
        Ok(())
    }

    fn project(&self, id: i64) -> Result<&Project> {
        self.source
            .projects
            .get(&id)
            .with_context(|| format!("project {id} is not in the manifest"))
    }

    /// Digest of everything a step reads from the snapshot, verified against the manifest.
    fn input(&self, step: Step) -> Result<String> {
        let input = match (step.subject, step.stage) {
            (Subject::Instance, _) => self.source.file("accounts.ndjson")?,
            (Subject::Group(id), _) => self.source.directory(&format!("groups/{id}"))?,
            (Subject::Project(id), Stage::Repository) => {
                self.source.file(&format!("projects/{id}/project.bundle"))?
            }
            // The manifest itself describes the fork network.
            (Subject::Project(_), Stage::Fork) => return Ok(self.source.manifest_sha256.clone()),
            (Subject::Project(id), stage) => self.source.file(&steps::relation(id, stage))?,
        };
        Ok(input.sha256)
    }

    async fn stage(&self, step: Step) -> Result<Finished> {
        let input_sha256 = self.input(step)?;
        let result_sha256 = match step.subject {
            Subject::Instance => {
                self.accounts().await?;
                None
            }
            Subject::Group(id) => {
                self.groups(id).await?;
                None
            }
            Subject::Project(id) if step.stage == Stage::Repository => {
                Some(self.import_repository(self.project(id)?).await?)
            }
            Subject::Project(id) => {
                let project = self.project(id)?;
                let command = match step.stage {
                    Stage::Fork => self.fork(project)?,
                    stage => self.relation(project, stage).await?,
                };
                run_import(self.db, command.parse()?).await?;
                None
            }
        };
        Ok(Finished {
            input_sha256,
            result_sha256,
        })
    }

    async fn accounts(&self) -> Result<()> {
        let mut command = Arguments::new("import-accounts")
            .option("--source-instance", &self.source.instance)
            .option("--source", self.source.file("accounts.ndjson")?.path);
        if self.source.has("existing-accounts.tsv") {
            let existing = self.source.file("existing-accounts.tsv")?;
            command = command.option("--existing", existing.path);
        }
        run_import(self.db, command.parse()?).await?;
        let accounts = self.account_map().await?;
        for row in self.source.namespaces.values() {
            let Some(owner) = row.owner_id else { continue };
            let local = accounts.get(&owner);
            ensure!(
                local.is_some() && local == row.target_path.as_ref(),
                "the personal namespace of source user {owner} is not mapped to that user's account; \
                 set its target_path in the inventory"
            );
        }
        Ok(())
    }

    async fn groups(&self, root: i64) -> Result<()> {
        let path = self
            .source
            .namespaces
            .get(&root)
            .and_then(|row| row.target_path.clone())
            .context("group has no target path")?;
        let owner = self
            .group_owner
            .context("the manifest contains groups; name their owner with --group-owner")?;
        let source = self.source.directory(&format!("groups/{root}"))?;
        let command = Arguments::new("import-groups")
            .option("--owner", owner)
            .option("--source", source.path)
            .option("--source-root", root.to_string())
            .option("--path", path)
            .option("--users", self.users().await?);
        run_import(self.db, command.parse()?).await?;
        self.check_group_paths().await
    }

    /// The group importer can rename only the root, so compare every nested path with the manifest.
    async fn check_group_paths(&self) -> Result<()> {
        let imported: Vec<(i64, String)> = sqlx::query_as(
            "SELECT g.source_group,n.full_path FROM gitlab_group_nodes g
             JOIN namespaces n ON n.id=g.namespace_id",
        )
        .fetch_all(self.db)
        .await?;
        for (id, path) in imported {
            if let Some(row) = self.source.namespaces.get(&id) {
                ensure!(
                    row.target_path.as_ref() == Some(&path),
                    "group {id} was imported as {path}, which differs from its target_path"
                );
            }
        }
        Ok(())
    }

    fn repository(&self, project: &Project) -> Result<Arguments> {
        let (owner, name) = project.route()?;
        Ok(Arguments::new("import-repository")
            .option("--owner", owner)
            .option("--name", name)
            .option("--repos", &self.storage)
            .option("--preserve-source-instance", &self.source.instance)
            .option(
                "--preserve-source-project-id",
                project.source_project.to_string(),
            ))
    }

    /// Preview first, so that the real import is pinned to the refs that were checked.
    async fn import_repository(&self, project: &Project) -> Result<String> {
        let bundle = format!("projects/{}/project.bundle", project.source_project);
        let bundle = self.source.file(&bundle)?.path;
        let command =
            || Ok::<_, anyhow::Error>(self.repository(project)?.option("--source", &bundle));
        let Command::ImportRepository(preview) = command()?.flag("--dry-run").parse()? else {
            bail!("unexpected repository import command");
        };
        let snapshot = crate::import::preview(self.db, preview).await?;
        let import = command()?.option("--expect-snapshot", &snapshot).parse()?;
        run_import(self.db, import).await?;
        Ok(snapshot)
    }

    fn fork(&self, project: &Project) -> Result<Arguments> {
        let parent = project.forked_from.context("project is not a fork")?;
        let path = self.scratch.path().join("forks.ndjson");
        let row = serde_json::json!({
            "id": project.source_project, "forked_from_project": {"id": parent},
        });
        fs::write(&path, format!("{row}\n"))?;
        Ok(Arguments::new("import-forks")
            .option("--actor", self.owner(project)?)
            .option("--source", path)
            .option("--projects", self.project_map()?))
    }

    async fn relation(&self, project: &Project, stage: Stage) -> Result<Arguments> {
        let name = format!("import-{}", stage.name().replace('_', "-"));
        let (owner, project_name) = project.route()?;
        let id = project.source_project;
        let mut command = Arguments::new(&name)
            .option("--owner", owner)
            .option("--name", project_name)
            .option("--source-project", id.to_string())
            .option(
                "--source",
                self.source.file(&steps::relation(id, stage))?.path,
            );
        if !matches!(stage, Stage::Labels | Stage::Milestones) {
            command = command.option("--users", self.users().await?);
        }
        if matches!(stage, Stage::Releases | Stage::MergeRequests) {
            command = command.option("--repos", &self.storage);
        }
        if stage == Stage::Issues {
            command = command.flag("--include-confidential");
        }
        if stage == Stage::MergeRequests {
            command = command
                .option("--actor", self.owner(project)?)
                .option("--projects", self.project_map()?);
        }
        Ok(command)
    }

    /// Compare the project with the manifest record by record and require private visibility.
    async fn verify(&self, project: &Project) -> Result<()> {
        let (owner, name) = project.route()?;
        let visibility: String =
            sqlx::query_scalar("SELECT visibility FROM projects WHERE api_id=$1")
                .bind(project.source_project)
                .fetch_one(self.db)
                .await?;
        ensure!(
            visibility == "private",
            "the target project is {visibility}; keep it private until cutover"
        );
        let tree = self
            .source
            .directory(&steps::tree(project.source_project))?;
        let command = Arguments::new("audit-project-export")
            .option("--owner", owner)
            .option("--name", name)
            .option("--source-project", project.source_project.to_string())
            .option("--source", tree.path)
            .option("--users", self.users().await?)
            .option("--projects", self.project_map()?)
            .option("--manifest", &self.manifest)
            .parse()?;
        run_import(self.db, command).await
    }

    fn owner<'b>(&'b self, project: &'b Project) -> Result<&'b str> {
        steps::owner(self.source, project, self.group_owner)
    }

    async fn account_map(&self) -> Result<BTreeMap<i64, String>> {
        let rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT source_user,username FROM gitlab_account_imports
             WHERE source_instance=$1 ORDER BY source_user",
        )
        .bind(&self.source.instance)
        .fetch_all(self.db)
        .await?;
        Ok(rows.into_iter().collect())
    }

    async fn users(&self) -> Result<PathBuf> {
        self.write_map("users.tsv", self.account_map().await?.into_iter())
    }

    fn project_map(&self) -> Result<PathBuf> {
        let rows = self.source.projects.values();
        self.write_map(
            "projects.tsv",
            rows.map(|row| (row.source_project, row.target_path.clone())),
        )
    }

    fn write_map(&self, name: &str, rows: impl Iterator<Item = (i64, String)>) -> Result<PathBuf> {
        let path = self.scratch.path().join(name);
        let mut file = fs::File::create(&path)?;
        for (id, local) in rows {
            writeln!(file, "{id}\t{local}")?;
        }
        Ok(path)
    }

    fn report(&mut self, error: Option<&anyhow::Error>) -> Report {
        let projects: Vec<_> = self
            .source
            .projects
            .values()
            .map(|project| ProjectReport {
                source_project: project.source_project,
                target_path: project.target_path.clone(),
                verified: self.verified.contains(&project.source_project),
                remaining: steps::remaining(project),
            })
            .collect();
        let status = if error.is_some() {
            "incomplete"
        } else if projects.iter().all(|project| project.remaining.is_empty()) {
            "verified"
        } else {
            "verified_with_remaining_work"
        };
        Report {
            format_version: 1,
            manifest_sha256: self.source.manifest_sha256.clone(),
            status,
            error: error.map(|error| format!("{error:#}")),
            steps: std::mem::take(&mut self.progress),
            projects,
        }
    }
}
