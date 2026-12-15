use super::{branches, compile_patterns, save_policy, tags};
use crate::{
    import_export::{fingerprint, read_rows},
    projects::git,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    path::{Path, PathBuf},
};

#[derive(clap::Args)]
pub struct Options {
    /// GitLab project ID for supplied protection files.
    #[arg(long, value_parser=clap::value_parser!(i64).range(1..))]
    pub source_project: Option<i64>,
    /// Install protected_branches.ndjson before exposing an imported repository.
    #[arg(long, requires = "source_project")]
    pub protected_branches: Option<PathBuf>,
    /// Install protected_tags.ndjson before exposing an imported repository.
    #[arg(long, requires = "source_project")]
    pub protected_tags: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Scope {
    project_id: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Level {
    access_level: u8,
    protected_branch_id: Option<i64>,
    protected_tag_id: Option<i64>,
    user_id: Option<i64>,
    group_id: Option<i64>,
    deploy_key_id: Option<i64>,
    #[serde(rename = "id")]
    _id: Option<i64>,
    #[serde(rename = "created_at")]
    _created_at: Option<String>,
    #[serde(rename = "updated_at")]
    _updated_at: Option<String>,
}

fn level(rows: Vec<Level>, parent: Option<i64>, branch: bool) -> Result<u8> {
    let mut allowed = None;
    for row in rows {
        ensure!(
            row.user_id.is_none() && row.group_id.is_none() && row.deploy_key_id.is_none(),
            "user, group and deploy-key exceptions cannot be represented by a project role"
        );
        let (local, other) = if branch {
            (row.protected_branch_id, row.protected_tag_id)
        } else {
            (row.protected_tag_id, row.protected_branch_id)
        };
        ensure!(
            other.is_none() && local.is_none_or(|id| Some(id) == parent),
            "access entry belongs to another rule"
        );
        ensure!(
            matches!(row.access_level, 0 | 30 | 40),
            "unsupported protected-ref access level"
        );
        if row.access_level > 0 {
            allowed = Some(allowed.unwrap_or(u8::MAX).min(row.access_level));
        }
    }
    Ok(allowed.unwrap_or(0))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Branch {
    id: Option<i64>,
    name: String,
    push_access_levels: Vec<Level>,
    merge_access_levels: Vec<Level>,
    #[serde(default)]
    unprotect_access_levels: Vec<serde_json::Value>,
    #[serde(default)]
    code_owner_approval_required: bool,
    #[serde(default)]
    allow_force_push: bool,
    #[serde(rename = "project_id")]
    _project_id: i64,
    #[serde(rename = "created_at")]
    _created_at: Option<String>,
    #[serde(rename = "updated_at")]
    _updated_at: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tag {
    id: Option<i64>,
    name: String,
    create_access_levels: Vec<Level>,
    #[serde(rename = "project_id")]
    _project_id: i64,
    #[serde(rename = "created_at")]
    _created_at: Option<String>,
    #[serde(rename = "updated_at")]
    _updated_at: Option<String>,
}

async fn read_rules<T>(
    path: Option<&Path>,
    project: i64,
    prefix: &str,
    parse: impl Fn(&[u8]) -> Result<(String, T)>,
) -> Result<Option<BTreeMap<String, T>>> {
    let Some(path) = path else { return Ok(None) };
    let mut rules = BTreeMap::new();
    let mut foreign = 0;
    read_rows(path, |line, _| {
        let scope: Scope = serde_json::from_slice(line)?;
        let id = scope
            .project_id
            .context("an unscoped or group protected-ref rule requires manual migration")?;
        if id != project {
            foreign += 1;
            return Ok(());
        }
        let (name, access) = parse(line)?;
        ensure!(
            rules.len() < 256 && rules.insert(name, access).is_none(),
            "duplicate or too many protected-ref patterns"
        );
        Ok(())
    })?;
    ensure!(
        foreign == 0 || !rules.is_empty(),
        "protection file has no rules in source project {project}; check the project ID"
    );
    for pattern in rules.keys() {
        let probe = super::pattern_probe(prefix, pattern).context("invalid protection pattern")?;
        ensure!(
            git()
                .args(["check-ref-format", &probe])
                .output()
                .await?
                .status
                .success(),
            "invalid protection pattern"
        );
    }
    compile_patterns(rules.keys())?;
    Ok(Some(rules))
}

#[derive(Serialize)]
pub struct Policy {
    project: i64,
    branches: Option<branches::Rules>,
    tags: Option<tags::Rules>,
}
impl Policy {
    pub async fn from_export(options: Options) -> Result<Option<Self>> {
        let Some(project) = options.source_project else {
            return Ok(None);
        };
        ensure!(
            options.protected_branches.is_some() || options.protected_tags.is_some(),
            "source project requires a branch or tag protection file"
        );
        let branches = read_rules(
            options.protected_branches.as_deref(),
            project,
            "refs/heads/",
            |line| {
                let row: Branch = serde_json::from_slice(line)?;
                ensure!(
                    row.id.is_none_or(|id| id > 0)
                        && !row.code_owner_approval_required
                        && row.unprotect_access_levels.is_empty(),
                    "code-owner approvals or custom unprotect rules require manual migration"
                );
                Ok((
                    row.name,
                    branches::Access {
                        push_access_level: level(row.push_access_levels, row.id, true)?,
                        merge_access_level: level(row.merge_access_levels, row.id, true)?,
                        allow_force_push: row.allow_force_push,
                        deploy_key_ids: Default::default(),
                    },
                ))
            },
        )
        .await?;
        let tags = read_rules(
            options.protected_tags.as_deref(),
            project,
            "refs/tags/",
            |line| {
                let row: Tag = serde_json::from_slice(line)?;
                ensure!(row.id.is_none_or(|id| id > 0), "invalid source tag rule");
                Ok((row.name, level(row.create_access_levels, row.id, false)?))
            },
        )
        .await?;
        Ok(Some(Self {
            project,
            branches,
            tags,
        }))
    }

    pub fn reservation(&self, refs: &[u8]) -> Result<Vec<u8>> {
        fingerprint(&("forge.import.protected-refs.v1", refs, self))
    }
    pub fn install(&self, repo: &Path) -> Result<()> {
        let dir = File::open(repo)?;
        if let Some(rules) = &self.branches {
            save_policy(repo, &dir, branches::FILE, rules).map_err(|e| anyhow::anyhow!(e.1))?;
        }
        if let Some(rules) = &self.tags {
            save_policy(repo, &dir, tags::FILE, rules).map_err(|e| anyhow::anyhow!(e.1))?;
        }
        Ok(())
    }
    pub fn verify(&self, repo: &Path) -> Result<()> {
        self.verify_for(repo, None, None)
    }

    pub fn verify_for(
        &self,
        repo: &Path,
        project: Option<uuid::Uuid>,
        source_instance: Option<&str>,
    ) -> Result<()> {
        // Even a missing file must not stand in for the explicitly supplied empty policy.
        if let Some(rules) = &self.branches {
            ensure!(
                branches::verify_import_baseline(
                    repo,
                    rules,
                    project,
                    source_instance,
                    self.project
                )?,
                "staged branch policy differs from the reserved import"
            );
        }
        if let Some(rules) = &self.tags {
            ensure!(
                repo.join(tags::FILE).is_file() && &tags::load_rules(repo)? == rules,
                "staged tag policy differs from the reserved import"
            );
        }
        Ok(())
    }
}
