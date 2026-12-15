use super::composition::{read, wildcard};
use crate::repository::Repo;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const MAX_KEY_LOOKUPS: usize = 256;
const MAX_TREE_BYTES: usize = 16 * 1024 * 1024;
const MAX_TREE_SCAN_BYTES: usize = 8 * MAX_TREE_BYTES;

#[derive(Deserialize)]
#[serde(transparent)]
pub(super) struct Definition(yaml_serde::Value);

impl Definition {
    pub(super) fn entries(self) -> Result<Vec<Cache<Key>>> {
        let entries = match self.0 {
            entry @ yaml_serde::Value::Mapping(_) => vec![entry],
            yaml_serde::Value::Sequence(entries) => entries,
            _ => bail!("cache must be a mapping or an array of mappings"),
        };
        ensure!(entries.len() <= 4, "no more than 4 caches can be created");
        entries
            .into_iter()
            .map(|entry| {
                ensure!(entry.is_mapping(), "cache entries must be mappings");
                let cache: Cache<Key> = yaml_serde::from_value(entry)?;
                cache.validate()?;
                Ok(cache)
            })
            .collect()
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Cache<TKey = String> {
    key: Option<TKey>,
    paths: Option<Vec<String>>,
    policy: Option<String>,
    when: Option<String>,
    untracked: Option<bool>,
    #[serde(default)]
    unprotect: bool,
    #[serde(default)]
    fallback_keys: Vec<String>,
}

#[derive(Clone, Deserialize)]
#[serde(try_from = "yaml_serde::Value")]
pub(super) enum Key {
    Literal(String),
    Files {
        kind: Lookup,
        paths: Vec<String>,
        prefix: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileKey {
    files: Option<Vec<String>>,
    files_commits: Option<Vec<String>>,
    prefix: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Lookup {
    Blob,
    Commit,
}

impl TryFrom<yaml_serde::Value> for Key {
    type Error = anyhow::Error;

    fn try_from(value: yaml_serde::Value) -> Result<Self> {
        match value {
            yaml_serde::Value::String(value) => {
                validate_key(&value)?;
                Ok(Self::Literal(value))
            }
            yaml_serde::Value::Mapping(_) => {
                let FileKey {
                    files,
                    files_commits,
                    prefix,
                } = yaml_serde::from_value(value)?;
                let (kind, mut paths) = match (files, files_commits) {
                    (Some(paths), None) => (Lookup::Blob, paths),
                    (None, Some(paths)) => (Lookup::Commit, paths),
                    _ => bail!("cache key must use exactly one of files, files_commits"),
                };
                ensure!(
                    (1..=2).contains(&paths.len()),
                    "cache key requires one or two file paths"
                );
                for path in &mut paths {
                    *path = path.trim_start_matches('/').to_owned();
                    ensure!(
                        path.is_empty() || super::valid_workspace_path(path),
                        "invalid cache key path"
                    );
                }
                if let Some(prefix) = &prefix {
                    validate_key(prefix)?;
                }
                Ok(Self::Files {
                    kind,
                    paths,
                    prefix,
                })
            }
            _ => bail!("cache key must be a string or mapping"),
        }
    }
}

fn validate_key(key: &str) -> Result<()> {
    let decoded = percent_encoding::percent_decode_str(key).decode_utf8_lossy();
    ensure!(
        key.len() <= 1024
            && !decoded.contains('/')
            && !matches!(decoded.as_ref(), "." | "..")
            && !decoded.chars().any(char::is_control),
        "invalid cache key"
    );
    Ok(())
}

impl Cache<Key> {
    fn validate(&self) -> Result<()> {
        if let Some(policy) = &self.policy {
            ensure!(
                matches!(policy.as_str(), "" | "pull-push" | "push" | "pull")
                    || policy
                        .strip_prefix('$')
                        .is_some_and(super::valid_variable_key),
                "cache policy should be a variable or one of pull-push, push, pull"
            );
        }
        if let Some(when) = &self.when {
            ensure!(
                matches!(when.as_str(), "on_success" | "on_failure" | "always"),
                "cache when should be one of on_success, on_failure, always"
            );
        }
        if let Some(paths) = &self.paths {
            ensure!(
                paths.len() <= 128 && paths.iter().all(|path| super::valid_workspace_path(path)),
                "invalid cache paths"
            );
        }
        ensure!(
            self.fallback_keys.len() <= 5
                && self
                    .fallback_keys
                    .iter()
                    .all(|key| key.len() <= 1024 && !key.chars().any(char::is_control)),
            "invalid cache fallback_keys"
        );
        Ok(())
    }
}

impl Cache {
    pub(crate) fn for_runner(&self, index: Option<i32>, protected: Option<bool>) -> Value {
        let index = index.map(|index| format!("-{index}")).unwrap_or_default();
        let suffix = match protected {
            Some(true) if !self.unprotect => "-protected",
            Some(_) => "-non_protected",
            None => "",
        };
        let wire_key = |key: &str| format!("{key}{index}{suffix}");
        json!({
            "key":wire_key(self.key.as_deref().unwrap_or("default")),
            "paths":self.paths,
            "policy":self.policy.as_deref().unwrap_or("pull-push"),
            "when":self.when.as_deref().unwrap_or("on_success"),
            "untracked":self.untracked,
            "fallback_keys":self.fallback_keys.iter().map(|key| wire_key(key)).collect::<Vec<_>>(),
        })
    }
}

pub(super) struct Resolver<'a> {
    repo: Option<(&'a Repo, &'a str)>,
    tree: Option<Vec<u8>>,
    tree_bytes_left: usize,
    digests: BTreeMap<(Lookup, Vec<String>), String>,
}

impl<'a> Resolver<'a> {
    pub(super) fn new(repo: Option<(&'a Repo, &'a str)>) -> Self {
        Self {
            repo,
            tree: None,
            tree_bytes_left: MAX_TREE_SCAN_BYTES,
            digests: BTreeMap::new(),
        }
    }

    pub(super) async fn resolve(&mut self, entries: Vec<Cache<Key>>) -> Result<Vec<Cache>> {
        let mut caches = Vec::with_capacity(entries.len());
        for (index, cache) in entries.into_iter().enumerate() {
            let Cache {
                key,
                paths,
                policy,
                when,
                untracked,
                unprotect,
                fallback_keys,
            } = cache;
            let key = match key {
                Some(Key::Files {
                    kind,
                    paths,
                    prefix,
                }) => {
                    let prefix = prefix.unwrap_or_else(|| match kind {
                        Lookup::Blob => {
                            let stems = paths
                                .iter()
                                .map(|path| path.split('.').next().unwrap_or_default())
                                .collect::<Vec<_>>()
                                .join("_");
                            format!("{index}_{stems}")
                        }
                        Lookup::Commit => index.to_string(),
                    });
                    let digest = self.digest(kind, paths).await?;
                    Some(if prefix.trim().is_empty() {
                        digest
                    } else {
                        format!("{prefix}-{digest}")
                    })
                }
                Some(Key::Literal(key)) => Some(key),
                None => None,
            };
            caches.push(Cache {
                key,
                paths,
                policy,
                when,
                untracked,
                unprotect,
                fallback_keys,
            });
        }
        Ok(caches)
    }

    async fn digest(&mut self, kind: Lookup, mut paths: Vec<String>) -> Result<String> {
        let Some((repo, sha)) = self.repo else {
            return Ok("default".into());
        };
        paths.retain(|path| !path.trim().is_empty());
        paths.sort_unstable();
        paths.dedup();
        let lookup = (kind, paths);
        if let Some(digest) = self.digests.get(&lookup) {
            return Ok(digest.clone());
        }
        ensure!(
            self.digests.len() < MAX_KEY_LOOKUPS,
            "too many distinct cache keys"
        );
        let mut hashes = BTreeSet::new();
        for path in &lookup.1 {
            self.lookup(repo, sha, kind, path, &mut hashes).await?;
        }
        let digest: String = if hashes.is_empty() {
            "default".into()
        } else {
            // GitLab's protocol hashes the sorted unique object IDs joined by a dash.
            let input = hashes.into_iter().collect::<Vec<_>>().join("-");
            let digest =
                ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, input.as_bytes());
            digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
        };
        self.digests.insert(lookup, digest.clone());
        Ok(digest)
    }

    async fn lookup(
        &mut self,
        repo: &Repo,
        sha: &str,
        kind: Lookup,
        path: &str,
        hashes: &mut BTreeSet<String>,
    ) -> Result<()> {
        match kind {
            Lookup::Blob if path.contains('*') => {
                if self.tree.is_none() {
                    self.tree = Some(
                        read(
                            repo,
                            &["ls-tree", "-rz", "--full-tree", sha],
                            MAX_TREE_BYTES,
                        )
                        .await?,
                    );
                }
                let pattern = wildcard(path)?;
                let tree = self.tree.as_deref().unwrap_or_default();
                ensure!(
                    tree.len() <= self.tree_bytes_left,
                    "cache key wildcard lookup exceeds the repository scan limit"
                );
                self.tree_bytes_left -= tree.len();
                hashes.extend(
                    blobs(tree)
                        .filter(|(file, _)| pattern.is_match(file))
                        .map(|(_, oid)| oid.to_owned()),
                );
            }
            Lookup::Blob => {
                let output = read(
                    repo,
                    &[
                        "--literal-pathspecs",
                        "ls-tree",
                        "-z",
                        "--full-tree",
                        sha,
                        "--",
                        path,
                    ],
                    8192,
                )
                .await?;
                hashes.extend(
                    blobs(&output)
                        .filter(|(file, _)| *file == path)
                        .map(|(_, oid)| oid.to_owned()),
                );
            }
            Lookup::Commit => {
                let output = read(
                    repo,
                    &[
                        "log",
                        "-1",
                        "--no-show-signature",
                        "--format=%H",
                        sha,
                        "--",
                        path,
                    ],
                    128,
                )
                .await?;
                hashes.extend(
                    std::str::from_utf8(&output)?
                        .split_whitespace()
                        .map(str::to_owned),
                );
            }
        }
        Ok(())
    }
}

fn blobs(tree: &[u8]) -> impl Iterator<Item = (&str, &str)> {
    tree.split(|byte| *byte == 0).filter_map(|entry| {
        let (header, path) = std::str::from_utf8(entry).ok()?.split_once('\t')?;
        let (_, oid) = header.split_once(" blob ")?;
        Some((path, oid))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path, process::Command};

    fn git(repo: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    async fn keys(path: &Path, sha: &str) -> Vec<String> {
        let repo = Repo::for_import(uuid::Uuid::nil(), path.join(".git"), "fixture".into());
        let source = br#"
job:
  script: echo ready
  cache:
    - key: {files: [/dependency.lock, missing.lock]}
    - key: {files_commits: [dependency.lock, missing.lock], prefix: history}
    - key: {files: ['**/*.lock'], prefix: glob}
    - key: {files: [absent.lock], prefix: ''}
"#;
        super::super::config::compile(
            yaml_serde::from_slice(source).unwrap(),
            None,
            None,
            false,
            Some((&repo, sha)),
        )
        .await
        .unwrap()
        .jobs[0]
            .cache
            .iter()
            .map(|cache| {
                cache.for_runner(None, Some(false))["key"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    #[tokio::test]
    async fn file_cache_keys_follow_immutable_git_revisions() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        git(
            path,
            &[
                "init",
                "-q",
                "--initial-branch=main",
                "--object-format=sha1",
            ],
        );
        git(path, &["config", "user.name", "Cache fixture"]);
        git(path, &["config", "user.email", "cache@example.test"]);
        for file in ["dependency.lock", "duplicate.lock"] {
            fs::write(path.join(file), "locked package\n").unwrap();
        }
        git(path, &["add", "dependency.lock", "duplicate.lock"]);
        git(path, &["commit", "-qm", "Write lock files"]);
        let initial = git(path, &["rev-parse", "HEAD"]);
        fs::write(path.join("README.md"), "unrelated edit\n").unwrap();
        git(path, &["add", "README.md"]);
        git(path, &["commit", "-qm", "Edit README"]);
        git(path, &["branch", "control"]);
        fs::write(path.join("dependency.lock"), "different package\n").unwrap();
        git(path, &["commit", "-qam", "Update lock"]);
        let changed = git(path, &["rev-parse", "HEAD"]);
        fs::write(path.join("dependency.lock"), "locked package\n").unwrap();
        git(path, &["commit", "-qam", "Restore lock contents"]);
        let restored = git(path, &["rev-parse", "HEAD"]);

        let original = keys(path, &initial).await;
        let digest = "f5243f2d9200ccf00532dac86b4b04d80c694c9c";
        assert_eq!(
            original[0],
            format!("0_dependency_missing-{digest}-non_protected")
        );
        assert_eq!(original[2], format!("glob-{digest}-non_protected"));
        assert_eq!(original[3], "default-non_protected");
        assert_eq!(
            keys(path, &git(path, &["rev-parse", "refs/heads/control"])).await,
            original
        );
        let changed = keys(path, &changed).await;
        let restored = keys(path, &restored).await;
        for index in 0..3 {
            assert_ne!(changed[index], original[index]);
        }
        assert_eq!(restored[0], original[0]);
        assert_ne!(restored[1], original[1]);
        assert_eq!(restored[2], original[2]);
    }
}
