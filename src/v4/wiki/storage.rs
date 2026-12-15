use crate::{
    access::{WebResult, internal},
    projects::git,
    repository::Repo,
    v4::{
        files::edit::{oid, stage_command},
        refs::write,
    },
};
use sqlx::PgPool;
use std::{fs::File, path::Path, process::Stdio};
use uuid::Uuid;

pub(super) const REDIRECTS: &str = ".gitlab/redirects.yml";
const PREPARED: &str = "refs/forge/wiki-prepared";
pub(crate) fn path(repos: &Path, project: Uuid) -> std::path::PathBuf {
    repos.join(format!("{project}.git")).join("forge-wiki.git")
}

pub(super) async fn locked(repos: &Path, project: Uuid) -> WebResult<File> {
    crate::discussion_policy::lock_file(
        &repos.join(format!("{project}.git/forge-wiki.lock")),
        true,
        "Wiki is busy",
    )
    .await
}

pub(super) async fn initialize(repo: &Repo) -> WebResult<()> {
    if repo.path.join("HEAD").is_file() {
        return Ok(());
    }
    let status = git()
        .args(["init", "--bare", "--initial-branch=main", "--template="])
        .arg(&repo.path)
        .stdout(Stdio::null())
        .status()
        .await
        .map_err(internal)?;
    if !status.success() {
        return Err(internal("Git could not initialize wiki"));
    }
    Ok(())
}

// SQL commits own publication. If a process exits between SQL commit and Git publication,
// the prepared ref keeps its objects reachable until the next writer or Git read repairs main.
pub(super) async fn publish(repo: &Repo, head: Option<&str>) -> WebResult<()> {
    if let Some(head) = head {
        repo.read(&["update-ref", "refs/heads/main", head], 128)
            .await?;
    }
    repo.read(&["update-ref", "-d", PREPARED], 128).await?;
    Ok(())
}

pub(super) async fn head(db: &PgPool, id: Uuid) -> WebResult<Option<String>> {
    sqlx::query_scalar("SELECT sha FROM wiki_commits WHERE project_id=$1 ORDER BY seq DESC LIMIT 1")
        .bind(id)
        .fetch_optional(db)
        .await
        .map_err(internal)
}

pub(super) async fn redirects(
    repo: &Repo,
    sha: &str,
) -> WebResult<std::collections::BTreeMap<String, String>> {
    let Some(bytes) = repo
        .output(
            &["cat-file", "blob", &format!("{sha}:{REDIRECTS}")],
            1024 * 1024,
        )
        .await?
    else {
        return Ok(Default::default());
    };
    yaml_serde::from_slice(&bytes).map_err(|_| crate::v4::bad_request("Invalid wiki redirect map"))
}

pub(super) async fn prepare(
    repo: &Repo,
    parent: Option<&str>,
    remove: Option<&str>,
    replace: Option<(&str, &[u8])>,
    message: &str,
    rename: Option<(&str, &str)>,
) -> WebResult<String> {
    let tmp = tempfile::tempdir().map_err(internal)?;
    let index = tmp.path().join("index");
    let command = || {
        let mut c = git();
        c.env("GIT_INDEX_FILE", &index);
        c
    };
    if let Some(old) = parent {
        stage_command(repo, command(), &["read-tree", old], Stdio::null(), 128).await?;
    }
    if let Some(file) = remove {
        let remove = format!("0 {}\t{file}\0", write::ZERO);
        stage_command(
            repo,
            command(),
            &["update-index", "-z", "--index-info"],
            write::input(remove.as_bytes())?,
            128,
        )
        .await?;
    }
    let redirect_yaml = if let Some((from, to)) = rename {
        let mut map = match parent {
            Some(sha) => redirects(repo, sha).await?,
            None => Default::default(),
        };
        map.remove(to);
        for target in map.values_mut() {
            if target == from {
                *target = to.to_owned();
            }
        }
        map.insert(from.to_owned(), to.to_owned());
        Some(format!(
            "---\n{}",
            yaml_serde::to_string(&map).map_err(internal)?
        ))
    } else if parent.is_none() {
        Some("--- {}\n".to_owned())
    } else {
        None
    };
    for (file, text) in replace
        .into_iter()
        .chain(redirect_yaml.as_deref().map(|s| (REDIRECTS, s.as_bytes())))
    {
        let blob = stage_command(
            repo,
            command(),
            &["hash-object", "-w", "--stdin"],
            write::input(text)?,
            128,
        )
        .await?;
        stage_command(
            repo,
            command(),
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                "100644",
                oid(&blob)?,
                file,
            ],
            Stdio::null(),
            128,
        )
        .await?;
    }
    let tree = stage_command(repo, command(), &["write-tree"], Stdio::null(), 128).await?;
    let mut args = vec!["commit-tree", oid(&tree)?];
    if let Some(old) = parent {
        args.extend(["-p", old]);
    }
    let email = format!("{}@forge.invalid", repo.actor);
    let mut commit = command();
    commit
        .env("GIT_AUTHOR_NAME", &repo.actor)
        .env("GIT_COMMITTER_NAME", &repo.actor)
        .env("GIT_AUTHOR_EMAIL", &email)
        .env("GIT_COMMITTER_EMAIL", &email);
    let raw = stage_command(repo, commit, &args, write::input(message.as_bytes())?, 128).await?;
    let sha = oid(&raw)?.to_owned();
    repo.read(&["update-ref", PREPARED, &sha], 128).await?;
    Ok(sha)
}
