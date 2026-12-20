use super::{compile_patterns, read_policy, save_policy, validate_pattern};
use crate::{
    access::{Permission, WebError, WebResult, internal, missing},
    repository::Repo,
};
use anyhow::{Result, ensure};
use axum::http::StatusCode;
use std::{collections::BTreeMap, fs::File, path::Path};

pub(super) const FILE: &str = "forge-protected-tags.json";
pub type Rules = BTreeMap<String, u8>;

pub(super) fn load_rules(repo: &Path) -> Result<Rules> {
    let rules: Rules = read_policy(repo, FILE)?;
    ensure!(
        rules.values().all(|level| matches!(level, 0 | 30 | 40)),
        "invalid tag access level"
    );
    Ok(rules)
}

pub struct Policy {
    patterns: regex::bytes::RegexSet,
    levels: Vec<u8>,
}

impl Policy {
    pub fn load(repo: &Path) -> Result<Self> {
        let rules = load_rules(repo)?;
        Ok(Self {
            patterns: compile_patterns(rules.keys())?,
            levels: rules.into_values().collect(),
        })
    }
    pub fn matches(&self, tag: &[u8]) -> bool {
        self.patterns.is_match(tag)
    }

    pub(crate) fn can_create(&self, tag: &[u8], level: u8) -> bool {
        let matched = self.patterns.matches(tag);
        !matched.matched_any()
            || matched
                .iter()
                .any(|i| self.levels[i] != 0 && level >= self.levels[i])
    }

    pub(super) fn check(
        &self,
        tag: &[u8],
        old: &[u8],
        new: &[u8],
        default_ref: Option<&[u8]>,
        level: u8,
        api_ref_update: bool,
    ) -> Result<()> {
        let deletion = new.iter().all(|b| *b == b'0');
        let creation = old.iter().all(|b| *b == b'0');
        if !deletion {
            ensure!(
                !tag.starts_with(b"-")
                    && tag != b"HEAD"
                    && ![b"refs/heads/".as_slice(), b"refs/tags/", b"refs/remotes/"]
                        .iter()
                        .any(|p| tag.starts_with(p))
                    && !tag
                        .get(..40)
                        .is_some_and(|sha| sha.iter().all(u8::is_ascii_hexdigit)),
                "invalid tag name"
            );
            ensure!(
                !creation || default_ref.and_then(|r| r.strip_prefix(b"refs/heads/")) != Some(tag),
                "tag cannot have the same name as the default branch"
            );
        }
        let matched = self.patterns.matches(tag);
        if !matched.matched_any() {
            return Ok(());
        }
        if deletion {
            ensure!(
                super::can_delete_protected_ref(level, api_ref_update),
                "protected tag deletion requires maintainer access and the web API"
            );
        } else {
            ensure!(creation, "cannot update a protected tag");
            ensure!(
                self.can_create(tag, level),
                "cannot create this protected tag"
            );
        }
        Ok(())
    }
}

pub async fn list(repo: &Repo) -> WebResult<Rules> {
    let path = repo.path.clone();
    tokio::task::spawn_blocking(move || load_rules(&path))
        .await
        .map_err(internal)?
        .map_err(internal)
}

pub async fn change(repo: &Repo, pattern: String, create_level: Option<u8>) -> WebResult<()> {
    write_rule(repo, pattern, create_level, false).await
}

pub(crate) async fn change_level(repo: &Repo, pattern: String, level: u8) -> WebResult<()> {
    write_rule(repo, pattern, Some(level), true).await
}

async fn write_rule(
    repo: &Repo,
    pattern: String,
    create_level: Option<u8>,
    edit: bool,
) -> WebResult<()> {
    if repo.permission < Permission::Maintain {
        return Err(WebError(
            StatusCode::FORBIDDEN,
            "Maintainer access required",
        ));
    }
    validate_pattern(repo, "refs/tags/", &pattern).await?;
    if create_level.is_some_and(|level| !matches!(level, 0 | 30 | 40)) {
        return Err(WebError(
            StatusCode::BAD_REQUEST,
            "Supported tag access levels are 0, 30 and 40",
        ));
    }
    let path = repo.path.clone();
    tokio::task::spawn_blocking(move || {
        let dir = File::open(&path).map_err(internal)?;
        dir.lock().map_err(internal)?;
        let mut rules = load_rules(&path).map_err(internal)?;
        match create_level {
            Some(level) if edit => {
                *rules.get_mut(&pattern).ok_or_else(missing)? = level;
            }
            Some(level) => {
                if rules.contains_key(&pattern) {
                    return Err(WebError(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "Tag protection rule already exists",
                    ));
                }
                if rules.len() >= 256 {
                    return Err(WebError(
                        StatusCode::CONFLICT,
                        "At most 256 protected tag rules per project",
                    ));
                }
                rules.insert(pattern, level);
            }
            None => {
                rules.remove(&pattern).ok_or_else(missing)?;
            }
        }
        save_policy(&path, &dir, FILE, &rules)
    })
    .await
    .map_err(internal)?
}
