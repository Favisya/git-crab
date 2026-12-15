use super::{KEY_FILE, Key};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{
    fs,
    io::{ErrorKind, Write},
    path::Path,
};
use tempfile::NamedTempFile;

mod values;

const PENDING: &str = ".forge-ci-variable-key-next";

fn temporary_key(root: &Path, bytes: &[u8; 32]) -> Result<NamedTempFile> {
    let mut file = NamedTempFile::new_in(root)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    Ok(file)
}

pub async fn run(db: &PgPool, repos: &Path, resume: bool) -> Result<()> {
    let directory = crate::backup::lock_storage(repos)?;
    let active = repos.join(KEY_FILE);
    let pending = repos.join(PENDING);
    let active_key = Key::read_bytes(&active)?;
    let active_fingerprint = Sha256::digest(active_key);
    let mut tx = db.begin().await?;
    // Publishing the new file requires a durable database commit.
    let fsync: String = sqlx::query_scalar("SHOW fsync").fetch_one(&mut *tx).await?;
    ensure!(fsync == "on", "CI key rotation requires PostgreSQL fsync");
    sqlx::query("SET LOCAL synchronous_commit=on")
        .execute(&mut *tx)
        .await?;
    let stored: Vec<u8> = sqlx::query_scalar(
        "SELECT fingerprint FROM ci_variable_key_state WHERE singleton FOR UPDATE",
    )
    .fetch_optional(&mut *tx)
    .await?
    .context("CI variable key state is missing")?;

    let next_key = match fs::symlink_metadata(&pending) {
        Ok(_) => {
            ensure!(resume, "CI key rotation is pending; repeat with --resume");
            Key::read_bytes(&pending)?
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            ensure!(
                stored == active_fingerprint.as_slice(),
                "CI variable key does not match this database"
            );
            if resume {
                tx.rollback().await?;
                println!("CI variable key is current; no rotation pending");
                return Ok(());
            }
            let bytes = rand::random::<[u8; 32]>();
            temporary_key(repos, &bytes)?.persist_noclobber(&pending)?;
            bytes
        }
        Err(error) => return Err(error).context("check for a pending CI key"),
    };
    // Keep the new key durable before any transaction can start using it.
    directory.sync_all()?;
    let next_fingerprint = Sha256::digest(next_key);
    let records = if stored == next_fingerprint.as_slice() {
        None
    } else {
        ensure!(
            stored == active_fingerprint.as_slice(),
            "neither CI key matches this database"
        );
        let old = Key::from_bytes(&active_key)?;
        let new = Key::from_bytes(&next_key)?;
        let count = values::reencrypt(&mut tx, &old, &new).await?;
        sqlx::query("UPDATE ci_variable_key_state SET fingerprint=$1 WHERE singleton")
            .bind(next_fingerprint.as_slice())
            .execute(&mut *tx)
            .await?;
        Some(count)
    };
    tx.commit().await?;

    // Leave the pending key intact until the active key replacement is durable.
    if active_fingerprint != next_fingerprint {
        temporary_key(repos, &next_key)?.persist(&active)?;
        directory.sync_all()?;
    }
    fs::remove_file(pending)?;
    directory.sync_all()?;
    if let Some(count) = records {
        println!("Rotated CI variable key and re-encrypted {count} values");
    } else {
        println!("Completed the pending CI variable key rotation");
    }
    Ok(())
}
