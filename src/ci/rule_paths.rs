use crate::{App, repository::Repo};
use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use globset::GlobBuilder;
use serde::Deserialize;
use std::{collections::BTreeMap, ffi::OsString, os::unix::ffi::OsStringExt, path::PathBuf};
use uuid::Uuid;
use yaml_serde::{Mapping, Value};

use super::composition::{ReadError, template_sha};

mod regexp;

const PATH_BYTES_LIMIT: u64 = 16 * 1024 * 1024;
const COMPARISONS_LIMIT: usize = 50_000;

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Changes {
    Paths(Vec<String>),
    Section(ChangePaths),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ChangePaths {
    paths: Option<Vec<String>>,
    regexp: Option<String>,
    compare_to: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Exists {
    Paths(Vec<String>),
    Section(ExistPaths),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ExistPaths {
    paths: Option<Vec<String>>,
    regexp: Option<String>,
    project: Option<String>,
    #[serde(rename = "ref")]
    reference: Option<String>,
}

pub(super) struct ProjectContext<'a, 'db> {
    pub app: &'a App,
    pub actor: &'a str,
    pub db: Option<&'db mut sqlx::PgConnection>,
    pub diagnostic_prefix: &'static str,
}

#[derive(Default)]
pub(super) struct TreeCache {
    previous: Option<(Uuid, String, Files)>,
}

impl TreeCache {
    pub async fn read(&mut self, repo: &Repo, sha: &str) -> Result<&Files> {
        if self
            .previous
            .as_ref()
            .is_none_or(|(id, revision, _)| *id != repo.id || revision != sha)
        {
            let files = Required::tree()
                .read(repo, sha, None)
                .await
                .map_err(|_| ReadError("read existence rule repository files"))?;
            self.previous = Some((repo.id, sha.to_owned(), files));
        }
        Ok(&self.previous.as_ref().expect("tree was loaded").2)
    }
}

impl Exists {
    fn pattern(&self) -> Result<Pattern<'_>> {
        match self {
            Self::Paths(paths) => Ok(Pattern::Globs(paths)),
            Self::Section(section) => {
                ensure!(
                    section.reference.is_none() || section.project.is_some(),
                    "rules:exists:ref requires a project"
                );
                Pattern::section(
                    section.paths.as_deref(),
                    section.regexp.as_deref(),
                    PathRule::Exists,
                )
            }
        }
    }

    pub fn has_project(&self) -> bool {
        matches!(self, Self::Section(section) if section.project.is_some())
    }

    pub fn validate_config(&self) -> Result<()> {
        self.pattern()?.validate_config(PathRule::Exists)
    }

    pub fn validate(&self, variables: &BTreeMap<&str, &str>) -> Result<()> {
        self.pattern()?.validate(variables, PathRule::Exists)
    }

    pub fn matches_local(
        &self,
        variables: &BTreeMap<&str, &str>,
        files: Option<&Files>,
    ) -> Result<bool> {
        self.pattern()?.matches(variables, files, PathRule::Exists)
    }

    pub async fn matches(
        &self,
        variables: &BTreeMap<&str, &str>,
        files: Option<&Files>,
        context: ProjectContext<'_, '_>,
        trees: &mut TreeCache,
    ) -> Result<bool> {
        let pattern = self.pattern()?;
        if let Self::Section(section) = self
            && let Some(project) = &section.project
        {
            let files = section
                .project_files(project, variables, context, trees)
                .await?;
            pattern.matches(variables, files, PathRule::Exists)
        } else {
            pattern.matches(variables, files, PathRule::Exists)
        }
    }
}

impl ExistPaths {
    async fn project_files<'a>(
        &self,
        project: &str,
        variables: &BTreeMap<&str, &str>,
        context: ProjectContext<'_, '_>,
        trees: &'a mut TreeCache,
    ) -> Result<Option<&'a Files>> {
        let expanded = super::expand_variables(project, variables, true);
        let repo = match crate::v4::ci_exists_repository(
            context.app,
            context.db,
            context.actor,
            &expanded,
        )
        .await
        {
            Ok(repo) => repo,
            Err(error) if matches!(error.0, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN) => {
                // The settings that feed CI rules can contain secrets. Report
                // the configured expression instead of interpolating values.
                return Err(RuleError(format!(
                    "{}rules:exists:project `{}` not found or access denied",
                    context.diagnostic_prefix, project
                ))
                .into());
            }
            Err(error) => return Err(ReadError(error.1).into()),
        };
        let reference = self
            .reference
            .as_deref()
            .map(|reference| super::expand_variables(reference, variables, true));
        let sha = match template_sha(&repo, reference.as_deref()).await {
            Ok(sha) => sha,
            Err(error) if error.is::<ReadError>() => return Err(error),
            Err(_) if self.reference.is_none() => return Ok(None),
            Err(_) => {
                return Err(RuleError(format!(
                    "{}rules:exists:ref `{}` is not a valid ref in project `{}`",
                    context.diagnostic_prefix,
                    self.reference.as_deref().unwrap_or_default(),
                    project
                ))
                .into());
            }
        };
        Ok(Some(trees.read(&repo, &sha).await?))
    }
}

#[derive(Default)]
pub(super) struct ComparisonCache {
    previous: Option<Comparison>,
}

struct Comparison {
    repo: Uuid,
    reference: String,
    sha: String,
    files: Files,
}

#[derive(Debug)]
pub(super) struct RuleError(pub String);

impl std::fmt::Display for RuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RuleError {}

#[derive(Debug)]
pub(super) struct RegexpSyntax {
    pub rule: &'static str,
    pub pattern: String,
    pub diagnostic: &'static str,
    message: String,
}

impl std::fmt::Display for RegexpSyntax {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RegexpSyntax {}

#[derive(Debug)]
pub(super) struct JobRegexpSyntax {
    pub job: String,
    pub syntax: RegexpSyntax,
}

impl std::fmt::Display for JobRegexpSyntax {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.syntax, f)
    }
}

impl std::error::Error for JobRegexpSyntax {}

impl Changes {
    fn pattern(&self) -> Result<Pattern<'_>> {
        match self {
            Self::Paths(paths) => Ok(Pattern::Globs(paths)),
            Self::Section(section) => Pattern::section(
                section.paths.as_deref(),
                section.regexp.as_deref(),
                PathRule::Changes,
            ),
        }
    }

    fn reference(&self) -> Option<&str> {
        match self {
            Self::Paths(_) => None,
            Self::Section(section) => section.compare_to.as_deref(),
        }
    }

    pub fn has_comparison(&self) -> bool {
        self.reference().is_some()
    }

    pub fn validate_config(&self) -> Result<()> {
        self.pattern()?.validate_config(PathRule::Changes)
    }

    pub fn validate(&self, variables: &BTreeMap<&str, &str>) -> Result<()> {
        self.pattern()?.validate(variables, PathRule::Changes)
    }

    pub async fn matches(
        &self,
        variables: &BTreeMap<&str, &str>,
        files: &Files,
        repo: &Repo,
        sha: Option<&str>,
        comparisons: &mut ComparisonCache,
    ) -> Result<bool> {
        let files = match self.reference() {
            Some(reference) => {
                let reference = super::expand_variables(reference, variables, true);
                comparisons
                    .read(repo, &reference, sha)
                    .await?
                    .unwrap_or(files)
            }
            None => files,
        };
        self.pattern()?
            .matches(variables, Some(files), PathRule::Changes)
    }
}

impl ComparisonCache {
    async fn read(
        &mut self,
        repo: &Repo,
        reference: &str,
        sha: Option<&str>,
    ) -> Result<Option<&Files>> {
        if let Some(sha) = sha
            && self.previous.as_ref().is_some_and(|entry| {
                entry.repo == repo.id && entry.reference == reference && entry.sha == sha
            })
        {
            return Ok(self.previous.as_ref().map(|entry| &entry.files));
        }
        let base = match template_sha(repo, Some(reference)).await {
            Ok(base) => base,
            Err(error) if error.is::<ReadError>() => return Err(error),
            Err(_) => {
                return Err(RuleError("rules:changes:compare_to is not a valid ref".into()).into());
            }
        };
        let Some(sha) = sha else { return Ok(None) };
        let files = Files::compare(repo, &base, sha)
            .await
            .map_err(|_| ReadError("read CI comparison changed files"))?;
        let entry = self.previous.insert(Comparison {
            repo: repo.id,
            reference: reference.to_owned(),
            sha: sha.to_owned(),
            files,
        });
        Ok(Some(&entry.files))
    }
}

#[derive(Default)]
pub(super) struct Required {
    changes: bool,
    exists: bool,
}

#[derive(Default)]
pub(super) struct Files {
    // A new ref or a manual pipeline has no diff. CE considers changes true then.
    modified: Option<Vec<PathBuf>>,
    existing: Vec<PathBuf>,
    directories: Vec<PathBuf>,
}

impl Required {
    pub fn changes() -> Self {
        Self {
            changes: true,
            exists: false,
        }
    }

    pub fn tree() -> Self {
        Self {
            changes: false,
            exists: true,
        }
    }

    pub fn from_config(root: &Mapping) -> Self {
        let mut needed = Self::default();
        for item in root.values() {
            if let Some(rules) = item.get("rules").and_then(Value::as_sequence) {
                for rule in rules {
                    needed.changes |= rule.get("changes").is_some_and(|changes| {
                        changes.get("compare_to").is_none_or(Value::is_null)
                    });
                    needed.exists |= rule
                        .get("exists")
                        .is_some_and(|exists| exists.get("project").is_none_or(Value::is_null));
                }
            }
        }
        needed
    }

    pub async fn read(self, repo: &Repo, sha: &str, before: Option<&str>) -> Result<Files> {
        let mut files = Files::default();
        if self.changes
            && let Some(previous) = before
        {
            let names = read_names(
                repo,
                &[
                    "diff",
                    "--name-only",
                    "--no-renames",
                    "--no-ext-diff",
                    "-z",
                    previous,
                    sha,
                    "--",
                ],
            )
            .await?;
            files.modified = Some(
                names
                    .split(|&byte| byte == 0)
                    .filter(|name| !name.is_empty())
                    .map(path)
                    .collect(),
            );
        }
        if self.exists {
            let entries = read_names(repo, &["ls-tree", "-rtz", "--full-tree", sha, "--"]).await?;
            for entry in entries
                .split(|&byte| byte == 0)
                .filter(|entry| !entry.is_empty())
            {
                let tab = entry
                    .iter()
                    .position(|&byte| byte == b'\t')
                    .context("invalid Git tree entry")?;
                let found = path(&entry[tab + 1..]);
                if entry.starts_with(b"040000 tree ") {
                    files.directories.push(found);
                } else {
                    files.existing.push(found);
                }
            }
        }
        Ok(files)
    }
}

impl Files {
    async fn compare(repo: &Repo, reference: &str, sha: &str) -> Result<Self> {
        let (status, output) = repo
            .run(crate::projects::git(), &["merge-base", reference, sha], 128)
            .await
            .map_err(|error| anyhow::anyhow!(error.1))?;
        if status.code() == Some(1) {
            return Ok(Self {
                modified: Some(Vec::new()),
                ..Self::default()
            });
        }
        ensure!(
            status.success(),
            "Git could not find the CI comparison merge base"
        );
        let base = std::str::from_utf8(&output)?.trim();
        ensure!(
            base.len() == 40 && base.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Git returned an invalid CI comparison merge base"
        );
        Required::changes().read(repo, sha, Some(base)).await
    }
}

async fn read_names(repo: &Repo, arguments: &[&str]) -> Result<Vec<u8>> {
    repo.read(arguments, PATH_BYTES_LIMIT)
        .await
        .map_err(|error| anyhow::anyhow!(error.1))
}

fn path(value: &[u8]) -> PathBuf {
    OsString::from_vec(value.to_vec()).into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathRule {
    Changes,
    Exists,
}

impl PathRule {
    const fn name(self) -> &'static str {
        match self {
            Self::Changes => "rules:changes",
            Self::Exists => "rules:exists",
        }
    }
}

enum Pattern<'a> {
    Globs(&'a [String]),
    Regexp(&'a str),
}

impl<'a> Pattern<'a> {
    fn section(
        globs: Option<&'a [String]>,
        expression: Option<&'a str>,
        rule: PathRule,
    ) -> Result<Self> {
        match (globs, expression) {
            (Some(globs), None) => Ok(Self::Globs(globs)),
            (None, Some(expression)) => Ok(Self::Regexp(expression)),
            _ => anyhow::bail!("{} requires either paths or regexp", rule.name()),
        }
    }

    fn validate_config(&self, rule: PathRule) -> Result<()> {
        match self {
            Self::Regexp(expression) => regexp::validate(expression, rule),
            Self::Globs(_) => Ok(()),
        }
    }

    fn validate(&self, variables: &BTreeMap<&str, &str>, rule: PathRule) -> Result<()> {
        match self {
            Self::Regexp(expression) => regexp::validate(expression, rule),
            Self::Globs(globs) => {
                matches_globs(globs, variables, None, rule == PathRule::Exists)?;
                Ok(())
            }
        }
    }

    fn matches(
        &self,
        variables: &BTreeMap<&str, &str>,
        files: Option<&Files>,
        rule: PathRule,
    ) -> Result<bool> {
        match self {
            Self::Globs(patterns) => {
                matches_globs(patterns, variables, files, rule == PathRule::Exists)
            }
            Self::Regexp(expression) => {
                let paths = match rule {
                    PathRule::Changes => match files.and_then(|files| files.modified.as_deref()) {
                        None => return Ok(files.is_some()),
                        Some([]) => return Ok(false),
                        Some(changed) => changed,
                    },
                    PathRule::Exists => files.map_or(&[][..], |files| files.existing.as_slice()),
                };
                let expanded = super::expand_variables(expression, variables, true);
                regexp::matches(&expanded, paths, rule)
            }
        }
    }
}

fn matches_globs(
    patterns: &[String],
    variables: &BTreeMap<&str, &str>,
    files: Option<&Files>,
    exists: bool,
) -> Result<bool> {
    ensure!(
        !patterns.is_empty() && patterns.len() <= 50,
        "invalid CI path rule count"
    );
    let mut matched = false;
    for pattern in patterns {
        ensure!(
            !pattern.is_empty() && pattern.len() <= 1024 && !pattern.contains('\0'),
            "invalid CI path rule pattern"
        );
        let expanded = super::expand_variables(pattern, variables, true);
        if expanded.is_empty() {
            continue;
        }
        ensure!(
            expanded.len() <= 4096 && !expanded.contains('\0'),
            "invalid expanded CI path rule pattern"
        );
        let directory = exists && expanded.ends_with('/');
        let text = if directory {
            expanded.trim_end_matches('/')
        } else {
            &expanded
        };
        let matcher = GlobBuilder::new(text)
            .literal_separator(true)
            .backslash_escape(true)
            .build()
            .map_err(|_| anyhow::anyhow!("invalid CI path glob"))?
            .compile_matcher();
        let Some(files) = files else { continue };
        let candidates = if directory {
            files.directories.as_slice()
        } else if exists {
            files.existing.as_slice()
        } else if let Some(modified) = &files.modified {
            modified.as_slice()
        } else {
            matched = true;
            continue;
        };
        let patterned = text.contains(['*', '?', '[', '{']);
        if (!exists || patterned)
            && candidates.len().saturating_mul(patterns.len()) > COMPARISONS_LIMIT
        {
            matched = true;
        } else if !matched {
            matched = candidates
                .iter()
                .any(|candidate| matcher.is_match(candidate));
        }
    }
    Ok(matched)
}
