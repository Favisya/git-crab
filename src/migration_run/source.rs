//! The approved manifest and the snapshot files that it lists.

use crate::migration_plan::{Namespace, NamespaceType, StoredFile, Support, sha256};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Document {
    format_version: u32,
    source: SourceInstance,
    stores: Vec<Store>,
    namespaces: Vec<Namespace>,
    projects: Vec<Project>,
}

#[derive(Deserialize)]
struct SourceInstance {
    source_instance: String,
}

#[derive(Deserialize)]
struct Store {
    #[serde(default)]
    files: Vec<StoredFile>,
}

#[derive(Clone, Deserialize)]
pub(super) struct Project {
    pub source_project: i64,
    pub target_path: String,
    pub namespace_id: i64,
    pub forked_from: Option<i64>,
    pub support: BTreeMap<String, Support>,
}

impl Project {
    /// Namespace and name on the target.
    pub fn route(&self) -> Result<(&str, &str)> {
        self.target_path
            .rsplit_once('/')
            .context("project target path has no namespace")
    }
}

pub(super) struct Source {
    pub instance: String,
    pub manifest_sha256: String,
    pub namespaces: BTreeMap<i64, Namespace>,
    pub projects: BTreeMap<i64, Project>,
    root: PathBuf,
    files: BTreeMap<String, StoredFile>,
}

/// Snapshot files that one stage reads, already compared with the manifest.
pub(super) struct Input {
    pub path: PathBuf,
    pub sha256: String,
}

impl Source {
    pub fn read(manifest: &Path, approved: &str, snapshot: &Path) -> Result<Self> {
        let content =
            std::fs::read(manifest).with_context(|| format!("open {}", manifest.display()))?;
        let manifest_sha256 = sha256(&content);
        ensure!(
            manifest_sha256 == approved,
            "the manifest differs from the approved digest"
        );
        let document: Document = serde_json::from_slice(&content).context("read manifest")?;
        ensure!(
            document.format_version == crate::migration_plan::FORMAT_VERSION,
            "unsupported manifest version {}",
            document.format_version
        );
        Ok(Self {
            instance: document.source.source_instance,
            manifest_sha256,
            namespaces: document
                .namespaces
                .into_iter()
                .map(|row| (row.id, row))
                .collect(),
            projects: document
                .projects
                .into_iter()
                .map(|row| (row.source_project, row))
                .collect(),
            root: snapshot.canonicalize().context("open snapshot directory")?,
            files: document
                .stores
                .into_iter()
                .flat_map(|store| store.files)
                .map(|file| (file.path.clone(), file))
                .collect(),
        })
    }

    pub fn has(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    /// Verify one listed file.
    pub fn file(&self, path: &str) -> Result<Input> {
        let file = self
            .files
            .get(path)
            .with_context(|| format!("{path} is not listed in the approved manifest"))?;
        self.verify(file)?;
        Ok(Input {
            path: self.root.join(path),
            sha256: file.sha256.clone(),
        })
    }

    /// Verify a directory. Its content must be exactly what the manifest lists below it.
    pub fn directory(&self, path: &str) -> Result<Input> {
        let prefix = format!("{path}/");
        let mut listed: BTreeMap<&str, &StoredFile> = self
            .files
            .iter()
            .filter(|(name, _)| name.starts_with(&prefix))
            .map(|(name, file)| (name.as_str(), file))
            .collect();
        ensure!(
            !listed.is_empty(),
            "{path} has no files in the approved manifest"
        );
        let mut hash = Sha256::new();
        for file in listed.values() {
            self.verify(file)?;
            hash.update(format!("{}  {}\n", file.sha256, file.path));
        }
        let mut pending = vec![path.to_owned()];
        while let Some(directory) = pending.pop() {
            for entry in std::fs::read_dir(self.root.join(&directory))? {
                let entry = entry?;
                let name = entry.file_name();
                let name = format!("{directory}/{}", name.to_string_lossy());
                if entry.file_type()?.is_dir() {
                    pending.push(name);
                } else {
                    ensure!(
                        listed.remove(name.as_str()).is_some(),
                        "{name} is not listed in the approved manifest"
                    );
                }
            }
        }
        Ok(Input {
            path: self.root.join(path),
            sha256: format!("{:x}", hash.finalize()),
        })
    }

    fn verify(&self, file: &StoredFile) -> Result<()> {
        let path = self.root.join(&file.path);
        ensure!(
            path.canonicalize().is_ok_and(|real| real == path),
            "{} is missing or a link",
            file.path
        );
        let mut input = File::open(&path)?;
        let mut hash = Sha256::new();
        io::copy(&mut input, &mut hash)?;
        ensure!(
            format!("{:x}", hash.finalize()) == file.sha256,
            "{} changed since the manifest was approved",
            file.path
        );
        Ok(())
    }

    pub fn is_personal(&self, project: &Project) -> bool {
        self.namespaces
            .get(&project.namespace_id)
            .is_some_and(|namespace| namespace.kind == NamespaceType::User)
    }
}
