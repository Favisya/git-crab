use super::{at, checked, fetch_public, git};
use anyhow::{Context, Result, ensure};
use std::{fs::Permissions, os::unix::fs::PermissionsExt, path::Path};
use tempfile::TempDir;

pub(crate) async fn unpack(
    source: &Path,
    storage: &Path,
    requested: Option<&str>,
) -> Result<TempDir> {
    tokio::fs::create_dir_all(storage).await?;
    let scratch = tempfile::Builder::new()
        .prefix(".bundle-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(storage.canonicalize()?)?;
    checked(
        git()
            .args(["init", "--bare", "--template=", "--initial-branch=main"])
            .arg(scratch.path()),
        "initialize bundle workspace",
    )
    .await?;
    // An empty object store rejects incremental bundles with prerequisites.
    checked(
        at(scratch.path()).args(["bundle", "verify"]).arg(source),
        "verify a complete Git bundle",
    )
    .await?;
    let head = checked(
        at(scratch.path())
            .args(["bundle", "list-heads"])
            .arg(source)
            .arg("HEAD"),
        "read bundle HEAD",
    )
    .await?;
    fetch_public(scratch.path(), source.as_os_str(), None).await?;
    let listing = checked(
        at(scratch.path()).args([
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "refs/heads/",
        ]),
        "read bundle branches",
    )
    .await?;
    let head_oid = head.strip_suffix(b" HEAD\n").filter(|v| v.len() == 40);
    let mut candidates = Vec::new();
    for row in listing.split(|b| *b == b'\n').filter(|row| !row.is_empty()) {
        let space = row
            .iter()
            .position(|b| *b == b' ')
            .context("invalid bundle branch record")?;
        let branch = row[space + 1..]
            .strip_prefix(b"refs/heads/")
            .context("invalid bundle branch")?;
        let matches = match requested {
            Some(name) => branch == name.as_bytes(),
            None => head_oid.is_none_or(|id| id == &row[..space]),
        };
        if matches {
            candidates.push(branch);
        }
    }
    ensure!(
        candidates.len() == 1,
        "cannot select a unique default branch from the bundle; supply --default-branch with an existing branch name"
    );
    let branch = std::str::from_utf8(candidates[0]).context("expected a UTF-8 default branch")?;
    ensure!(
        branch.len() <= 255
            && !branch.starts_with('-')
            && !branch.starts_with("refs/")
            && branch != "HEAD",
        "unsupported bundle default branch"
    );
    checked(
        at(scratch.path()).args(["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")]),
        "set the bundle default branch",
    )
    .await?;
    // A bundle pack may contain internal refs' objects. The ordinary bare import
    // negotiates a second transfer over file://, sending only public ref history.
    Ok(scratch)
}
