use crate::{Route, commit, quarantine::Quarantine, wire};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Offset};
use std::{
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::AsyncWriteExt;

pub(crate) struct Annotation {
    pub message: Vec<u8>,
    pub signature: Vec<u8>,
}

impl Annotation {
    pub fn new(
        name: &[u8],
        email: &[u8],
        timezone: &str,
        time: Option<wire::Timestamp>,
        message: Vec<u8>,
    ) -> Option<Self> {
        let identity = Identity::new(name, email, timezone, time)?;
        let mut signature = identity.name;
        signature.extend_from_slice(b" <");
        signature.extend(identity.email);
        signature.extend_from_slice(b"> ");
        signature.extend(identity.date.into_bytes());
        Some(Self { message, signature })
    }
}

pub(crate) struct Identity {
    pub name: Vec<u8>,
    pub email: Vec<u8>,
    pub date: String,
}

impl Identity {
    pub fn new(
        name: &[u8],
        email: &[u8],
        timezone: &str,
        time: Option<wire::Timestamp>,
    ) -> Option<Self> {
        let seconds = match time {
            Some(time) if (0..1_000_000_000).contains(&time.nanos) => time.seconds,
            None => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_secs()
                .try_into()
                .ok()?,
            _ => return None,
        };
        let zone = if timezone.is_empty() {
            chrono_tz::UTC
        } else {
            timezone.parse().ok()?
        };
        let offset = DateTime::from_timestamp(seconds, 0)?
            .with_timezone(&zone)
            .offset()
            .fix()
            .local_minus_utc();
        let sign = if offset < 0 { '-' } else { '+' };
        let minutes = offset.unsigned_abs() / 60;
        Some(Self {
            name: signature_part(name).collect(),
            email: signature_part(email).collect(),
            date: format!("{seconds} {sign}{:02}{:02}", minutes / 60, minutes % 60),
        })
    }
}

fn signature_part(bytes: &[u8]) -> impl Iterator<Item = u8> + '_ {
    bytes
        .iter()
        .copied()
        .filter(|byte| !matches!(byte, b'\n' | b'<' | b'>'))
}

pub(crate) struct Prepared {
    pub id: String,
    directory: Quarantine,
}

impl Prepared {
    pub async fn write(
        route: &Route,
        name: &[u8],
        target: &str,
        target_type: &str,
        annotation: &Annotation,
    ) -> Result<Self> {
        let directory = Quarantine::create(&route.repository)?;
        let mut tag = format!("object {target}\ntype {target_type}\ntag ").into_bytes();
        tag.extend_from_slice(name);
        tag.extend_from_slice(b"\ntagger ");
        tag.extend_from_slice(&annotation.signature);
        tag.extend_from_slice(b"\n\n");
        tag.extend_from_slice(&annotation.message);
        let output = tokio::time::timeout(Duration::from_secs(5), async {
            let mut process = directory
                .git(route)
                .arg("mktag")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            let mut stdin = process.stdin.take().context("missing mktag stdin")?;
            stdin.write_all(&tag).await?;
            drop(stdin);
            Ok::<_, anyhow::Error>(process.wait_with_output().await?)
        })
        .await
        .context("creating quarantined tag timed out")??;
        let id = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
        ensure!(
            output.status.success() && id.len() == target.len() && commit::object_id(id),
            "Git could not write annotated tag"
        );
        Ok(Self {
            id: std::str::from_utf8(id)?.into(),
            directory,
        })
    }

    pub fn repository(&self, main: &wire::Repository) -> wire::Repository {
        self.directory.repository(main)
    }

    pub async fn promote(&self, route: &Route) -> Result<()> {
        self.directory.publish(&route.repository).await?;
        let output = tokio::time::timeout(
            Duration::from_secs(5),
            commit::git_command(&route.git, &route.repository)
                .args(["cat-file", "-t", &self.id])
                .output(),
        )
        .await
        .context("checking approved tag object timed out")??;
        ensure!(
            output.status.success() && output.stdout == b"tag\n",
            "approved tag object is missing"
        );
        Ok(())
    }
}
