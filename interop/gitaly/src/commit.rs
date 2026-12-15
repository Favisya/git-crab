use crate::{
    history::{self, Selection},
    wire::{Commit, CommitAuthor, CommitStatsResponse, Timestamp},
};
use anyhow::{Context, Result, ensure};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

const GITALY_MESSAGE_LIMIT: usize = 10 * 1024;

pub fn supported_revision(bytes: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(bytes).ok()?;
    if text.len() > 1024 || text.starts_with('/') || text.starts_with('-') {
        return None;
    }
    (!text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/_.-".contains(&byte)))
    .then_some(text)
}

pub async fn read(git: &Path, repository: &Path, revision: &str) -> Result<Option<Commit>> {
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut batch = CommitBatch::start(git, repository)?;
        let commit = batch.find(&format!("{revision}^{{commit}}")).await?;
        batch.finish().await?;
        Ok(commit)
    })
    .await
    .context("Git commit read timed out")?
}

pub async fn history(
    git: &Path,
    repository: &Path,
    arguments: Vec<String>,
    selection: Selection,
) -> Result<Vec<Commit>> {
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut command = git_command(git, repository);
        command.args(arguments).stdin(Stdio::null());
        let page = match selection {
            Selection::Offset(skip) => {
                let order = command.output().await?;
                ensure!(
                    order.status.success(),
                    "Git could not list the requested history"
                );
                std::str::from_utf8(&order.stdout)?
                    .lines()
                    .skip(skip)
                    .map(str::to_owned)
                    .collect()
            }
            Selection::After { id, count } => {
                let mut git = command.stdout(Stdio::piped()).spawn()?;
                let output = git.stdout.take().context("missing Git history output")?;
                let page = history::read_after(BufReader::new(output), &id, count).await?;
                if page.len() == count {
                    // The page is complete. Stop consuming the remaining history.
                    git.kill().await?;
                } else {
                    ensure!(
                        git.wait().await?.success(),
                        "Git could not list the requested history"
                    );
                }
                page
            }
        };
        if page.is_empty() {
            return Ok(Vec::new());
        }
        let mut batch = CommitBatch::start(git, repository)?;
        let mut commits = Vec::with_capacity(page.len());
        for id in page {
            ensure!(object_id(id.as_bytes()), "invalid history object ID");
            commits.push(
                batch
                    .find(&id)
                    .await?
                    .context("history object disappeared")?,
            );
        }
        batch.finish().await?;
        Ok(commits)
    })
    .await
    .context("Git history read timed out")?
}

pub async fn stats(git: &Path, repository: &Path, revision: &str) -> Result<CommitStatsResponse> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let commit = read(git, repository, revision)
            .await?
            .context("commit not found")?;
        let mut command = git_command(git, repository);
        if let Some(parent) = commit.parent_ids.first() {
            command.args([
                "diff",
                "--numstat",
                "--no-ext-diff",
                parent,
                &commit.id,
                "--",
            ]);
        } else {
            command.args([
                "diff-tree",
                "--root",
                "--no-commit-id",
                "--numstat",
                "--no-ext-diff",
                "-r",
                &commit.id,
                "--",
            ]);
        }
        let mut diff = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut output = diff
            .stdout
            .take()
            .context("missing Git stats output")?
            .take(8 * 1024 * 1024 + 1);
        let mut bytes = Vec::new();
        output.read_to_end(&mut bytes).await?;
        ensure!(
            bytes.len() <= 8 * 1024 * 1024,
            "commit diff statistics exceed output limit"
        );
        ensure!(
            diff.wait().await?.success(),
            "Git could not compare the commit to its parent"
        );
        parse_stats(commit.id, &bytes)
    })
    .await
    .context("Git commit statistics timed out")?
}

fn parse_stats(oid: String, data: &[u8]) -> Result<CommitStatsResponse> {
    let mut stats = CommitStatsResponse {
        oid,
        ..CommitStatsResponse::default()
    };
    for line in data
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let mut fields = line.splitn(3, |byte| *byte == b'\t');
        let added = fields.next().context("missing additions")?;
        let removed = fields.next().context("missing deletions")?;
        ensure!(fields.next().is_some(), "missing diff path");
        stats.files += 1;
        if added == b"-" && removed == b"-" {
            continue;
        }
        let added: i32 = std::str::from_utf8(added)?.parse()?;
        let removed: i32 = std::str::from_utf8(removed)?.parse()?;
        stats.additions = stats
            .additions
            .checked_add(added)
            .context("too many additions")?;
        stats.deletions = stats
            .deletions
            .checked_add(removed)
            .context("too many deletions")?;
    }
    Ok(stats)
}

pub(crate) fn git_command(git: &Path, repository: &Path) -> Command {
    let mut command = Command::new(git);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .arg("--git-dir")
        .arg(repository)
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

struct CommitBatch {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl CommitBatch {
    fn start(git: &Path, repository: &Path) -> Result<Self> {
        let mut child = git_command(git, repository)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().context("missing Git input")?;
        let stdout = BufReader::new(child.stdout.take().context("missing Git output")?);
        Ok(Self {
            child,
            stdin,
            stdout,
        })
    }

    async fn find(&mut self, revision: &str) -> Result<Option<Commit>> {
        self.stdin
            .write_all(format!("{revision}\n").as_bytes())
            .await?;
        let mut header = String::new();
        (&mut self.stdout).take(2048).read_line(&mut header).await?;
        let header = header.trim_end();
        if header.ends_with(" missing") {
            return Ok(None);
        }
        let mut fields = header.split(' ');
        let id = fields
            .next()
            .filter(|id| object_id(id.as_bytes()))
            .context("invalid Git object ID")?;
        ensure!(
            fields.next() == Some("commit"),
            "Git returned a non-commit object"
        );
        let size = fields
            .next()
            .context("missing Git object size")?
            .parse::<usize>()?;
        // Delegate unusually large messages to the original Gitaly implementation.
        ensure!(
            size <= 128 * 1024,
            "commit exceeds the native response limit"
        );
        let mut raw = vec![0; size];
        self.stdout.read_exact(&mut raw).await?;
        ensure!(
            self.stdout.read_u8().await? == b'\n',
            "Git object delimiter is missing"
        );
        parse(id, &raw)
            .map(Some)
            .context("unsupported commit format")
    }

    async fn finish(self) -> Result<()> {
        let Self {
            mut child, stdin, ..
        } = self;
        drop(stdin);
        ensure!(
            child.wait().await?.success(),
            "Git could not read commit objects"
        );
        Ok(())
    }
}

pub fn object_id(bytes: &[u8]) -> bool {
    matches!(bytes.len(), 40 | 64) && bytes.iter().all(u8::is_ascii_hexdigit)
}

fn parse(id: &str, raw: &[u8]) -> Option<Commit> {
    let separator = raw.windows(2).position(|bytes| bytes == b"\n\n")?;
    let body = &raw[separator + 2..];
    let subject = body.split(|byte| *byte == b'\n').next()?;
    let subject_end = subject
        .iter()
        .rposition(|byte| *byte != b'\r')
        .map_or(0, |index| index + 1);
    let mut commit = Commit {
        id: id.into(),
        body: body[..body.len().min(GITALY_MESSAGE_LIMIT)].to_vec(),
        subject: subject[..subject_end].to_vec(),
        body_size: body.len() as i64,
        ..Commit::default()
    };
    for line in raw[..separator].split(|byte| *byte == b'\n') {
        let split = line.iter().position(|byte| *byte == b' ')?;
        let (key, value) = (&line[..split], &line[split + 1..]);
        match key {
            b"tree" => commit.tree_id = oid(value)?,
            b"parent" => commit.parent_ids.push(oid(value)?),
            b"author" => commit.author = Some(author(value)?),
            b"committer" => commit.committer = Some(author(value)?),
            b"encoding" => commit.encoding = std::str::from_utf8(value).ok()?.into(),
            // Signed and unusual objects stay with the original parser.
            _ => return None,
        }
    }
    (!commit.tree_id.is_empty() && commit.author.is_some() && commit.committer.is_some())
        .then_some(commit)
}

fn oid(bytes: &[u8]) -> Option<String> {
    object_id(bytes).then(|| String::from_utf8_lossy(bytes).into_owned())
}

fn author(bytes: &[u8]) -> Option<CommitAuthor> {
    let start = bytes.iter().position(|byte| *byte == b'<')?;
    let end = bytes[start + 1..].iter().position(|byte| *byte == b'>')? + start + 1;
    let name = &bytes[..start];
    let email = &bytes[start + 1..end];
    let mut fields = std::str::from_utf8(&bytes[end + 1..])
        .ok()?
        .split_ascii_whitespace();
    let seconds = fields.next()?.parse().ok()?;
    let timezone = fields.next()?.as_bytes();
    if fields.next().is_some() {
        return None;
    }
    Some(CommitAuthor {
        name: name.strip_suffix(b" ").unwrap_or(name).to_vec(),
        email: email.to_vec(),
        date: Some(Timestamp { seconds, nanos: 0 }),
        timezone: timezone.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::{GITALY_MESSAGE_LIMIT, parse, supported_revision};

    #[test]
    fn preserves_raw_encoding_and_truncates_the_message() {
        let id = "23a00b5042a89a2bc7a7231e9b8130a0aac2718b";
        let mut object = format!(
            "tree {id}\nparent {id}\nauthor Alice <a@example.test> 123 -0300\n\
             committer Bob <b@example.test> 456 +0530\nencoding ISO-8859-1\n\n"
        )
        .into_bytes();
        object.extend_from_slice(b"Caf\xe9\r\n\n");
        object.extend(std::iter::repeat_n(b'x', GITALY_MESSAGE_LIMIT));
        let commit = parse(id, &object).unwrap();
        assert_eq!(commit.subject, b"Caf\xe9");
        assert_eq!(commit.body.len(), GITALY_MESSAGE_LIMIT);
        assert_eq!(commit.body_size as usize, GITALY_MESSAGE_LIMIT + 7);
        assert_eq!(commit.encoding, "ISO-8859-1");
        assert_eq!(commit.parent_ids, vec![id]);
        assert_eq!(commit.author.unwrap().timezone, b"-0300");
        assert_eq!(commit.committer.unwrap().date.unwrap().seconds, 456);
    }

    #[test]
    fn limits_the_native_route_to_literal_revisions() {
        assert_eq!(
            supported_revision(b"refs/heads/fix-1"),
            Some("refs/heads/fix-1")
        );
        for revision in [b"HEAD~1".as_slice(), b"-v", b"HEAD\nmain", b"HEAD:file"] {
            assert_eq!(supported_revision(revision), None);
        }
    }
}
