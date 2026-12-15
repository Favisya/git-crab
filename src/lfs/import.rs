use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, clap::ValueEnum)]
enum Layout {
    Client,
    Gitlab,
}

#[derive(clap::Args)]
pub(crate) struct Options {
    #[arg(long)]
    owner: String,
    #[arg(long)]
    name: String,
    /// Project-local Git LFS cache or the GitLab LFS objects directory.
    #[arg(long)]
    source: PathBuf,
    #[arg(long, value_enum, default_value = "client")]
    layout: Layout,
    /// Project-scoped TSV of SHA-256 and size in bytes, required for shared GitLab storage.
    #[arg(long, required_if_eq("layout", "gitlab"))]
    manifest: Option<PathBuf>,
    #[arg(long, env = "FORGE_REPOS", default_value = "./repositories")]
    repos: PathBuf,
}

fn manifest(path: &Path) -> Result<BTreeMap<String, u64>> {
    let mut allowed = BTreeMap::new();
    for (line_no, line) in BufReader::new(File::open(path).context("open project LFS manifest")?)
        .lines()
        .enumerate()
    {
        let line = line?;
        let (oid, bytes) = line
            .split_once('\t')
            .with_context(|| format!("expected OID<TAB>size on line {}", line_no + 1))?;
        ensure!(super::valid_oid(oid), "invalid OID on line {}", line_no + 1);
        let bytes = bytes
            .parse::<u64>()
            .with_context(|| format!("invalid size on line {}", line_no + 1))?;
        ensure!(
            allowed
                .insert(oid.to_owned(), bytes)
                .is_none_or(|previous| previous == bytes),
            "conflicting sizes for {oid}"
        );
    }
    Ok(allowed)
}

pub(crate) fn verified_copy(
    file: File,
    mut output: impl Write,
    oid: &str,
    size: u64,
) -> Result<()> {
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() == size,
        "size mismatch for {oid}, expected {size} bytes"
    );
    let mut file = file.take(size + 1);
    let mut digest = Sha256::new();
    let mut buffer = [0; 65536];
    let mut bytes = 0;
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        digest.update(&buffer[..n]);
        output.write_all(&buffer[..n])?;
    }
    ensure!(
        bytes == size && format!("{:x}", digest.finalize()) == oid,
        "LFS size or SHA-256 mismatch for {oid}"
    );
    Ok(())
}

/// Only the Git history already copied into the new repository grants access to an object.
pub(crate) fn copy_fork(source: &Path, destination: &Path) -> Result<()> {
    let mut wanted = BTreeMap::new();
    super::pointers::visit(destination, None, |oid, size| {
        ensure!(size <= super::MAX_SIZE, "LFS object exceeds size limit");
        ensure!(
            wanted
                .insert(oid.to_owned(), size)
                .is_none_or(|prior| prior == size),
            "inconsistent LFS pointer sizes"
        );
        Ok(())
    })?;
    for (oid, size) in wanted {
        let target = super::object_path(destination, &oid);
        let shard = target.parent().context("missing LFS shard")?;
        fs::create_dir_all(shard)?;
        let file = File::create_new(&target)?;
        verified_copy(
            File::open(super::object_path(source, &oid))?,
            &file,
            &oid,
            size,
        )?;
        file.sync_all()?;
    }
    Ok(())
}

/// The private staging store contains only objects already size- and hash-verified by copy_fork.
pub(crate) fn publish_staged(stage: &Path, repo: &Path) -> Result<()> {
    let store = stage.join("forge-lfs");
    if !store.try_exists()? {
        return Ok(());
    }
    for shard in fs::read_dir(&store)? {
        let shard = shard?;
        let out = repo.join("forge-lfs").join(shard.file_name());
        fs::create_dir_all(&out)?;
        for object in fs::read_dir(shard.path())? {
            let object = object?;
            let final_path = out.join(object.file_name());
            match fs::hard_link(object.path(), &final_path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    let oid = format!(
                        "{}{}",
                        shard.file_name().to_string_lossy(),
                        object.file_name().to_string_lossy()
                    );
                    verified_copy(
                        File::open(final_path)?,
                        io::sink(),
                        &oid,
                        object.metadata()?.len(),
                    )?;
                }
                Err(e) => return Err(e.into()),
            }
        }
        File::open(out)?.sync_all()?;
    }
    File::open(repo.join("forge-lfs"))?.sync_all()?;
    Ok(())
}

impl Options {
    fn copy(&self, repo: &Path) -> Result<()> {
        let source = self
            .source
            .canonicalize()
            .context("find LFS source directory")?;
        ensure!(source.is_dir(), "expected an LFS source directory");
        let allowed = self.manifest.as_deref().map(manifest).transpose()?;
        ensure!(
            !matches!(self.layout, Layout::Gitlab) || allowed.is_some(),
            "GitLab storage requires a project manifest"
        );
        let lock = File::open(repo)?;
        lock.lock().context("lock project during LFS import")?;
        let mut wanted = BTreeMap::new();
        let pointers = super::pointers::visit(repo, None, |oid, size| {
            ensure!(size <= super::MAX_SIZE, "LFS object {oid} exceeds 1 GiB");
            if let Some(allowed) = &allowed {
                ensure!(
                    allowed.get(oid) == Some(&size),
                    "project manifest does not authorize {oid} ({size} bytes)"
                );
            }
            ensure!(
                wanted
                    .insert(oid.to_owned(), size)
                    .is_none_or(|prior| prior == size),
                "inconsistent pointer sizes for {oid}"
            );
            Ok(())
        })?;

        let stage = self.repos.join(super::STAGING);
        fs::create_dir_all(&stage)?;
        let key = repo
            .file_stem()
            .and_then(|s| s.to_str())
            .context("invalid repository name")?;
        let prefix = format!("import-{key}-");
        // The project lock excludes another importer for this prefix. An interrupted
        // copy can leave only its unpublished temp file outside the bare repository.
        for entry in fs::read_dir(&stage)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with(&prefix)
                && entry.file_type()?.is_file()
            {
                fs::remove_file(entry.path())?;
            }
        }
        let mut copied = 0;
        let mut existing = 0;
        for (oid, size) in wanted {
            let destination = super::object_path(repo, &oid);
            if destination.try_exists()? {
                verified_copy(File::open(&destination)?, io::sink(), &oid, size)
                    .context("verify existing project object")?;
                existing += 1;
                continue;
            }
            let name = match self.layout {
                Layout::Client => oid.as_str(),
                Layout::Gitlab => &oid[4..],
            };
            let path = source
                .join(&oid[..2])
                .join(&oid[2..4])
                .join(name)
                .canonicalize()
                .with_context(|| format!("find source LFS object {oid}"))?;
            ensure!(
                path.starts_with(&source),
                "object {oid} is outside the source directory"
            );
            let mut temp = tempfile::Builder::new()
                .prefix(&prefix)
                .tempfile_in(&stage)?;
            verified_copy(File::open(path)?, temp.as_file_mut(), &oid, size)?;
            temp.as_file().sync_all()?;
            let shard = destination.parent().context("missing shard path")?;
            fs::create_dir_all(shard)?;
            temp.persist_noclobber(&destination)
                .context("publish verified LFS object")?;
            File::open(shard)?.sync_all()?;
            File::open(shard.parent().context("missing store path")?)?.sync_all()?;
            File::open(repo)?.sync_all()?;
            copied += 1;
        }
        println!(
            "LFS import {}/{}: {copied} copied, {existing} already verified, {pointers} reachable pointer blobs",
            self.owner, self.name
        );
        Ok(())
    }
}

pub(crate) async fn run(db: &sqlx::PgPool, options: Options) -> Result<()> {
    let repo = super::project_path(db, &options.repos, &options.owner, &options.name).await?;
    tokio::task::spawn_blocking(move || options.copy(&repo)).await?
}
