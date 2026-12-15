//! Scoped writer for CE profile fields. Rails owns the authenticated form.
use anyhow::{Context, Result, ensure};
use clap::Parser;
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, QueryBuilder, postgres::PgPoolOptions};
use std::{
    collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::Semaphore,
};

const MAX_REQUEST: u64 = 64 * 1024;
const DEADLINE: Duration = Duration::from_secs(4);

#[derive(Parser)]
struct Options {
    #[arg(long)]
    socket: PathBuf,
    #[arg(long)]
    database_url_file: PathBuf,
    #[arg(long, value_parser = clap::value_parser!(i64).range(1..))]
    user_id: i64,
}

#[derive(Clone, Copy, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
enum Field {
    Bio,
    JobTitle,
    Location,
    Pronouns,
    Pronunciation,
    Company,
    WebsiteUrl,
    Linkedin,
    Twitter,
    Discord,
    Bluesky,
    Mastodon,
    Github,
    Orcid,
}

impl Field {
    fn column(self) -> &'static str {
        match self {
            Self::Bio => "bio",
            Self::JobTitle => "job_title",
            Self::Location => "location",
            Self::Pronouns => "pronouns",
            Self::Pronunciation => "pronunciation",
            Self::Company => "company",
            Self::WebsiteUrl => "website_url",
            Self::Linkedin => "linkedin",
            Self::Twitter => "twitter",
            Self::Discord => "discord",
            Self::Bluesky => "bluesky",
            Self::Mastodon => "mastodon",
            Self::Github => "github",
            Self::Orcid => "orcid",
        }
    }

    fn valid(self, value: Option<&str>) -> bool {
        let limit = match self {
            Self::Bio | Self::Pronunciation => 255,
            Self::JobTitle => 200,
            Self::Bluesky | Self::Orcid => 256,
            Self::Location
            | Self::Company
            | Self::WebsiteUrl
            | Self::Linkedin
            | Self::Twitter
            | Self::Discord
            | Self::Mastodon
            | Self::Github => 500,
            Self::Pronouns => 50,
        };
        match value {
            Some(value) => !value.contains('\0') && value.chars().count() <= limit,
            None => matches!(self, Self::Pronouns | Self::Pronunciation),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change<T> {
    before: T,
    after: T,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    user_id: i64,
    changes: BTreeMap<Field, Change<Option<String>>>,
    private_profile: Option<Change<bool>>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Reply {
    Saved,
    Conflict,
    Invalid,
    Unavailable,
}

async fn update(pool: &PgPool, expected_user: i64, request: Request) -> Result<Reply> {
    if request.user_id != expected_user
        || (request.changes.is_empty() && request.private_profile.is_none())
        || request
            .changes
            .iter()
            .any(|(field, change)| !field.valid(change.after.as_deref()))
    {
        return Ok(Reply::Invalid);
    }
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '2500ms'")
        .execute(&mut *tx)
        .await?;
    // Lock the active user before the profile row. An update needs the stronger lock
    // up front so that concurrent privacy changes do not race a row lock upgrade.
    let lock = if request.private_profile.is_some() {
        "SELECT private_profile FROM users WHERE id=$1 AND state='active' FOR NO KEY UPDATE"
    } else {
        "SELECT private_profile FROM users WHERE id=$1 AND state='active' FOR SHARE"
    };
    let Some(was_private) = sqlx::query_scalar::<_, bool>(lock)
        .bind(expected_user)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(Reply::Conflict);
    };
    if let Some(change) = request.private_profile.as_ref()
        && change.before != was_private
    {
        return Ok(Reply::Conflict);
    }
    if !request.changes.is_empty() {
        let mut query: QueryBuilder<'_, Postgres> = QueryBuilder::new("UPDATE user_details SET ");
        let mut assignments = query.separated(", ");
        for (field, change) in &request.changes {
            assignments
                .push(field.column())
                .push_unseparated("=")
                .push_bind_unseparated(change.after.as_deref());
        }
        query.push(" WHERE user_id=").push_bind(expected_user);
        for (field, change) in &request.changes {
            query
                .push(" AND ")
                .push(field.column())
                .push(" IS NOT DISTINCT FROM ")
                .push_bind(change.before.as_deref());
        }
        let changed = query.build().execute(&mut *tx).await?.rows_affected();
        ensure!(changed <= 1, "multiple CE profile rows");
        if changed == 0 {
            return Ok(Reply::Conflict);
        }
    }
    if let Some(change) = request.private_profile {
        sqlx::query("UPDATE users SET private_profile=$2,updated_at=now() WHERE id=$1")
            .bind(expected_user)
            .bind(change.after)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Reply::Saved)
}

async fn session(mut socket: UnixStream, pool: PgPool, user_id: i64) -> Result<()> {
    let mut bytes = Vec::new();
    let reply = match tokio::time::timeout(DEADLINE, async {
        let mut reader = BufReader::new(&mut socket).take(MAX_REQUEST + 1);
        reader.read_until(b'\n', &mut bytes).await?;
        if bytes.len() as u64 > MAX_REQUEST || bytes.last() != Some(&b'\n') {
            return Ok(Reply::Invalid);
        }
        match serde_json::from_slice::<Request>(&bytes) {
            Ok(request) => update(&pool, user_id, request).await,
            Err(_) => Ok(Reply::Invalid),
        }
    })
    .await
    {
        Ok(Ok(reply)) => reply,
        _ => {
            // Profile values and database credentials are never logged.
            eprintln!("CE profile write did not complete");
            Reply::Unavailable
        }
    };
    let mut response = serde_json::to_vec(&reply)?;
    response.push(b'\n');
    tokio::time::timeout(DEADLINE, socket.write_all(&response)).await??;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let options = Options::parse();
    let parent = options
        .socket
        .parent()
        .context("profile socket needs a directory")?;
    let directory = fs::symlink_metadata(parent)?;
    ensure!(
        directory.is_dir() && directory.permissions().mode() & 0o077 == 0,
        "profile socket must be inside a private directory"
    );
    let url = fs::read_to_string(&options.database_url_file)
        .context("read CE profile database settings")?;
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(DEADLINE)
        .connect(url.trim())
        .await
        .map_err(|_| anyhow::anyhow!("connect to CE profile database"))?;
    let listener = UnixListener::bind(&options.socket)?;
    fs::set_permissions(&options.socket, fs::Permissions::from_mode(0o600))?;
    eprintln!("CE profile writer ready");
    let available = Arc::new(Semaphore::new(8));
    loop {
        let permit = Arc::clone(&available).acquire_owned().await?;
        let (socket, _) = listener.accept().await?;
        let pool = pool.clone();
        let user_id = options.user_id;
        tokio::spawn(async move {
            let _permit = permit;
            if session(socket, pool, user_id).await.is_err() {
                eprintln!("CE profile client disconnected");
            }
        });
    }
}
