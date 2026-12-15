use crate::{Route, commit, tag::Identity, wire};
use anyhow::{Context, Result, ensure};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    ffi::OsStr,
    fs::{self, DirBuilder, File},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

pub(crate) enum MergeTree {
    Clean(String),
    Conflicts(Vec<Vec<u8>>),
}

pub(crate) struct Quarantine {
    absolute: PathBuf,
    relative: String,
}

impl Quarantine {
    pub(crate) fn create(repo: &Path) -> Result<Self> {
        let mut nonce = [0_u8; 16];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| anyhow::anyhow!("generate quarantine name"))?;
        let relative = format!("objects/incoming-forge-{:032x}", u128::from_be_bytes(nonce));
        let absolute = repo.join(&relative);
        DirBuilder::new()
            .mode(0o700)
            .create(&absolute)
            .context("create object quarantine")?;
        Ok(Self { absolute, relative })
    }
}

impl Drop for Quarantine {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.absolute) {
            eprintln!("Could not clean up object quarantine: {error}");
        }
    }
}

impl Quarantine {
    pub(crate) fn git(&self, route: &Route) -> Command {
        let mut command = commit::git_command(&route.git, &route.repository);
        command.env("GIT_OBJECT_DIRECTORY", &self.absolute).env(
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            route.repository.join("objects"),
        );
        command
    }

    pub(crate) fn repository(&self, main: &wire::Repository) -> wire::Repository {
        wire::Repository {
            object_directory: self.relative.clone(),
            alternate_object_directories: vec!["objects".into()],
            ..main.clone()
        }
    }

    pub(crate) async fn merge_tree(
        &self,
        route: &Route,
        start: &str,
        end: &str,
    ) -> Result<MergeTree> {
        let (status, data) = tokio::time::timeout(Duration::from_secs(14), async {
            let mut process = self
                .git(route)
                .args([
                    "merge-tree",
                    "--write-tree",
                    "--allow-unrelated-histories",
                    "--name-only",
                    "-z",
                    start,
                    end,
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()?;
            const LIMIT: u64 = 1024 * 1024;
            let mut data = Vec::new();
            process
                .stdout
                .take()
                .context("missing merge-tree stdout")?
                .take(LIMIT + 1)
                .read_to_end(&mut data)
                .await?;
            ensure!(
                data.len() as u64 <= LIMIT,
                "merge result exceeds the output limit"
            );
            Ok::<_, anyhow::Error>((process.wait().await?, data))
        })
        .await
        .context("computing merge tree timed out")??;

        if status.code() == Some(1) {
            let files = data
                .split(|byte| *byte == 0)
                .skip(1)
                .take_while(|part| !part.is_empty())
                .map(<[u8]>::to_vec)
                .collect();
            return Ok(MergeTree::Conflicts(files));
        }

        ensure!(status.success(), "Git could not compute the merge tree");
        let tree = data
            .split(|byte| matches!(byte, b'\n' | 0))
            .next()
            .context("missing merge tree")?;
        ensure!(
            tree.len() == start.len() && commit::object_id(tree),
            "invalid Git object ID in merge response"
        );
        Ok(MergeTree::Clean(std::str::from_utf8(tree)?.into()))
    }

    pub(crate) async fn write_unsigned_commit(
        &self,
        route: &Route,
        tree: &str,
        parents: &[&str],
        author: &Identity,
        committer: &Identity,
        message: &[u8],
    ) -> Result<String> {
        let output = tokio::time::timeout(Duration::from_secs(8), async {
            let mut command = self.git(route);
            command.args(["commit-tree", "--no-gpg-sign"]);
            for parent in parents {
                command.args(["-p", parent]);
            }
            let mut child = command
                .args(["-F", "-", tree])
                .env("GIT_AUTHOR_NAME", OsStr::from_bytes(&author.name))
                .env("GIT_AUTHOR_EMAIL", OsStr::from_bytes(&author.email))
                .env("GIT_AUTHOR_DATE", format!("@{}", author.date))
                .env("GIT_COMMITTER_NAME", OsStr::from_bytes(&committer.name))
                .env("GIT_COMMITTER_EMAIL", OsStr::from_bytes(&committer.email))
                .env("GIT_COMMITTER_DATE", format!("@{}", committer.date))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            let mut stdin = child.stdin.take().context("missing commit-tree stdin")?;
            stdin.write_all(message).await?;
            drop(stdin);
            Ok::<_, anyhow::Error>(child.wait_with_output().await?)
        })
        .await
        .context("creating quarantined commit timed out")??;
        let oid = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
        ensure!(
            output.status.success() && oid.len() == tree.len() && commit::object_id(oid),
            "Git could not write the commit"
        );
        Ok(std::str::from_utf8(oid)?.into())
    }

    /// The Git commands in this path write loose objects in the repository's filesystem.
    pub(crate) async fn publish(&self, repository: &Path) -> Result<()> {
        let source = self.absolute.clone();
        let target = repository.join("objects");
        tokio::task::spawn_blocking(move || -> Result<()> {
            for dir in fs::read_dir(source)? {
                let dir = dir?;
                let prefix = dir.file_name();
                let prefix = prefix.as_encoded_bytes();
                ensure!(
                    dir.file_type()?.is_dir()
                        && prefix.len() == 2
                        && prefix.iter().all(u8::is_ascii_hexdigit),
                    "unexpected quarantine directory"
                );
                let destination = target.join(dir.file_name());
                fs::create_dir_all(&destination)?;
                for object in fs::read_dir(dir.path())? {
                    let object = object?;
                    let name = object.file_name();
                    let bytes = name.as_encoded_bytes();
                    ensure!(
                        object.file_type()?.is_file()
                            && matches!(bytes.len(), 38 | 62)
                            && bytes.iter().all(u8::is_ascii_hexdigit),
                        "unexpected quarantine object"
                    );
                    File::open(object.path())?.sync_all()?;
                    match fs::hard_link(object.path(), destination.join(name)) {
                        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
                            return Err(error.into());
                        }
                        _ => {}
                    }
                }
                File::open(destination)?.sync_all()?;
            }
            File::open(target)?.sync_all()?;
            Ok(())
        })
        .await?
    }
}
