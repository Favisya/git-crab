use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path};

pub(crate) async fn run(db: &sqlx::PgPool, storage: &Path, owner: &str, name: &str) -> Result<()> {
    let repo = super::project_path(db, storage, owner, name).await?;
    let (files, bytes, pointers) = tokio::task::spawn_blocking(move || -> Result<_> {
        let lock = fs::File::open(&repo)?;
        lock.lock().context("wait for repository writers")?;
        let (files, bytes) = stored_objects(&repo.join("forge-lfs"), true)?;
        let pointers = super::pointers::scan(&repo, None)?;
        Ok((files, bytes, pointers))
    })
    .await??;
    println!(
        "LFS OK: {owner}/{name}, {files} stored objects, {bytes} bytes, {pointers} reachable pointer blobs"
    );
    Ok(())
}

pub(crate) fn stored_objects(store: &Path, verify_checksum: bool) -> Result<(u64, u64)> {
    let mut files = 0;
    let mut bytes = 0;
    let dirs = match fs::read_dir(store) {
        Ok(value) => value,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(err) => return Err(err.into()),
    };
    for dir in dirs {
        let dir = dir?;
        let prefix = dir
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("invalid LFS shard"))?;
        ensure!(
            prefix.len() == 2 && dir.file_type()?.is_dir(),
            "invalid LFS shard"
        );
        for entry in fs::read_dir(dir.path())? {
            let entry = entry?;
            let oid = format!("{prefix}{}", entry.file_name().to_string_lossy());
            ensure!(
                super::valid_oid(&oid) && entry.file_type()?.is_file(),
                "invalid LFS object entry"
            );
            let size = if verify_checksum {
                let mut file = fs::File::open(entry.path())?;
                let mut hash = Sha256::new();
                let size = io::copy(&mut file, &mut hash)?;
                ensure!(
                    format!("{:x}", hash.finalize()) == oid,
                    "LFS checksum mismatch for {oid}"
                );
                size
            } else {
                entry.metadata()?.len()
            };
            files += 1;
            bytes += size;
        }
    }
    Ok((files, bytes))
}
