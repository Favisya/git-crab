use crate::{access, import_export, sessions};
use anyhow::{Context, Result, ensure};
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, types::Json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Args)]
pub struct Options {
    /// Stable identifier of this GitLab instance, shared by repeated imports.
    #[arg(long)]
    source_instance: String,
    /// NDJSON from scripts/export-accounts.sql on the source database.
    #[arg(long)]
    source: PathBuf,
    /// Explicit source-ID to existing local-username TSV for known accounts.
    #[arg(long)]
    existing: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportedAccount {
    id: i64,
    username: Option<String>,
    name: Option<String>,
    state: Option<String>,
    user_type: Option<i16>,
    #[serde(default = "default_external")]
    external: Option<bool>,
    verified_primary_email: Option<String>,
    profile: Option<Profile>,
}

fn default_external() -> Option<bool> {
    Some(false)
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    pub(crate) bio: Option<String>,
    pub(crate) location: Option<String>,
    pub(crate) website_url: Option<String>,
    pub(crate) organization: Option<String>,
    pub(crate) job_title: Option<String>,
    pub(crate) pronouns: Option<String>,
    pub(crate) pronunciation: Option<String>,
    pub(crate) linkedin: Option<String>,
    pub(crate) twitter: Option<String>,
    pub(crate) discord: Option<String>,
    pub(crate) bluesky: Option<String>,
    pub(crate) mastodon: Option<String>,
    pub(crate) github: Option<String>,
    pub(crate) orcid: Option<String>,
    pub(crate) preferred_language: Option<String>,
    pub(crate) text_editor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) appearance: Option<crate::profile_settings::Appearance>,
    pub(crate) private_profile: Option<bool>,
    pub(crate) timezone: Option<String>,
    pub(crate) include_private_contributions: Option<bool>,
    pub(crate) achievements_enabled: Option<bool>,
}

impl Profile {
    fn validate(&self, source_id: i64) -> Result<()> {
        if let Some(error) = self.validation_error() {
            anyhow::bail!("{error} in source account {source_id}");
        }
        Ok(())
    }

    pub(crate) fn validation_error(&self) -> Option<String> {
        if self
            .appearance
            .as_ref()
            .is_some_and(|appearance| !appearance.valid())
        {
            return Some("Unknown appearance preference".into());
        }
        if !matches!(
            self.text_editor.as_deref(),
            None | Some("plain_text_editor" | "rich_text_editor" | "not_set")
        ) {
            return Some("Unknown text editor".into());
        }
        for (label, value, limit) in [
            ("Bio", &self.bio, 255),
            ("Location", &self.location, 500),
            ("Website URL", &self.website_url, 500),
            ("Organization", &self.organization, 500),
            ("Job title", &self.job_title, 200),
            ("Pronouns", &self.pronouns, 50),
            ("Pronunciation", &self.pronunciation, 255),
            ("LinkedIn", &self.linkedin, 500),
            ("Twitter", &self.twitter, 500),
            ("Discord", &self.discord, 500),
            ("Bluesky", &self.bluesky, 500),
            ("Mastodon", &self.mastodon, 500),
            ("GitHub", &self.github, 500),
            ("ORCID", &self.orcid, 500),
            ("Preferred language", &self.preferred_language, 64),
        ] {
            if let Some(value) = value {
                if value.contains('\0') {
                    return Some(format!("{label} contains an invalid character"));
                }
                if value.chars().count() > limit {
                    return Some(format!(
                        "{label} is too long (maximum is {limit} characters)"
                    ));
                }
            }
        }
        if self.website_url.as_deref().is_some_and(|value| {
            !value.trim().is_empty()
                && !url::Url::parse(value)
                    .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        }) {
            return Some("Website URL is not a valid URL".into());
        }

        static DISCORD: LazyLock<regex::Regex> =
            LazyLock::new(|| regex::Regex::new(r"\A[0-9]{17,20}\z").unwrap());
        static BLUESKY: LazyLock<regex::Regex> =
            LazyLock::new(|| regex::Regex::new(r"\Adid:plc:[a-z0-9]{24}\z").unwrap());
        static MASTODON: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
                r"\A@?[A-Za-z0-9_][A-Za-z0-9_.%+-]*@[A-Za-z0-9_.-]+\.[A-Za-z0-9_]{2,}\z",
            )
            .unwrap()
        });
        static ORCID: LazyLock<regex::Regex> =
            LazyLock::new(|| regex::Regex::new(r"\A(?:[0-9]{4}-){3}[0-9]{3}[0-9X]\z").unwrap());
        for (value, pattern, error) in [
            (
                &self.discord,
                &*DISCORD,
                "Discord must contain only a discord user ID.",
            ),
            (
                &self.bluesky,
                &*BLUESKY,
                "Bluesky must contain only a bluesky did:plc identifier.",
            ),
            (
                &self.mastodon,
                &*MASTODON,
                "Mastodon must contain only a mastodon handle.",
            ),
            (
                &self.orcid,
                &*ORCID,
                "ORCID must contain only a valid ORCID.",
            ),
        ] {
            if value
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty() && !pattern.is_match(value))
            {
                return Some(error.into());
            }
        }
        None
    }

    pub(crate) fn fill_entity(&self, user: &mut Value, account_details: bool) {
        user["bio"] = json!(self.bio);
        user["location"] = json!(self.location);
        user["website_url"] = json!(self.website_url);
        user["organization"] = json!(self.organization);
        user["job_title"] = json!(self.job_title);
        user["pronouns"] = json!(self.pronouns);
        for (field, value) in [
            ("linkedin", &self.linkedin),
            ("twitter", &self.twitter),
            ("discord", &self.discord),
            ("github", &self.github),
        ] {
            if let Some(value) = value {
                user[field] = json!(value);
            }
        }
        if account_details {
            user["preferred_language"] = json!(self.preferred_language);
            user["private_profile"] = json!(self.private_profile);
        }
    }
}

impl ExportedAccount {
    fn active_human(&self) -> bool {
        active_human(self.state.as_deref(), self.user_type)
    }

    async fn require_matching_external(
        &self,
        connection: &mut PgConnection,
        username: &str,
    ) -> Result<()> {
        let local: Option<bool> =
            sqlx::query_scalar("SELECT external IS TRUE FROM accounts WHERE username=$1 FOR SHARE")
                .bind(username)
                .fetch_optional(connection)
                .await?;
        let local = local.with_context(|| {
            format!(
                "source account {} is mapped to a missing local user",
                self.id
            )
        })?;
        ensure!(
            local == (self.external == Some(true)),
            "source account {} has a different external flag than the mapped local user",
            self.id
        );
        Ok(())
    }

    async fn provision(&self, connection: &mut PgConnection, username: &str) -> Result<()> {
        let name = self
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty());
        ensure!(
            name.is_none_or(|name| name.len() <= 1024 && !name.chars().any(char::is_control)),
            "invalid display name in source account {}",
            self.id
        );
        let email = self.verified_primary_email.as_deref();
        ensure!(
            email.is_none_or(sessions::valid_email),
            "invalid verified address in source account {}",
            self.id
        );
        if let Some(profile) = &self.profile {
            profile.validate(self.id)?;
        }
        if let Some(email) = email {
            sessions::registration::lock_identity(connection, username, email).await
        } else {
            sessions::registration::lock_username(connection, username).await
        }
        .map_err(|error| anyhow::anyhow!(error.1))?;
        let (_, digest) = access::random_credential("unissued_");
        let inserted = sqlx::query(
            "INSERT INTO accounts(username, display_name, primary_email, token_digest, profile_details, external)
             SELECT $1,$2,$3,$4,$5,$6 WHERE NOT EXISTS (
                SELECT FROM account_registrations WHERE username=$1 OR lower(email)=lower($3)
             ) ON CONFLICT DO NOTHING",
        )
        .bind(username)
        .bind(name)
        .bind(email)
        .bind(digest.as_slice())
        .bind(self.profile.as_ref().map(Json))
        .bind(self.external)
        .execute(connection)
        .await?;
        ensure!(
            inserted.rows_affected() == 1,
            "source account {} conflicts with a local account or registration",
            self.id
        );
        Ok(())
    }
}

fn load(path: &Path) -> Result<BTreeMap<i64, ExportedAccount>> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(meta.is_file(), "expected a regular account snapshot");
    let mut rows = BTreeMap::new();
    import_export::read_rows(path, |line, _| {
        let account: ExportedAccount = serde_json::from_slice(line)?;
        ensure!(
            account.id > 0 && !rows.contains_key(&account.id),
            "invalid or duplicate source account ID"
        );
        rows.insert(account.id, account);
        Ok(())
    })?;
    Ok(rows)
}

/// Source IDs the accounts step must map before it can finish.
pub(crate) fn active_ids(path: &Path) -> Result<BTreeSet<i64>> {
    Ok(load(path)?
        .into_values()
        .filter(ExportedAccount::active_human)
        .map(|account| account.id)
        .collect())
}

pub(crate) fn active_human(state: Option<&str>, user_type: Option<i16>) -> bool {
    state == Some("active") && user_type.is_none_or(|value| value == 0)
}

pub(crate) fn validate_source_instance(source_instance: &str) -> Result<()> {
    ensure!(
        (1..=128).contains(&source_instance.len())
            && source_instance
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
        "invalid source-instance identifier"
    );
    Ok(())
}

pub async fn run(db: &PgPool, options: Options) -> Result<()> {
    validate_source_instance(&options.source_instance)?;
    let rows = load(&options.source)?;
    let mappings = options
        .existing
        .as_deref()
        .map(crate::import_members::mapping)
        .transpose()?
        .unwrap_or_default();
    ensure!(
        mappings.keys().all(|id| rows.contains_key(id)),
        "explicit mapping references an account absent from the snapshot"
    );
    let mut tx = db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('forge-import-accounts',0))")
        .execute(&mut *tx)
        .await?;
    let mut output = String::new();
    let (mut created, mut associated, mut previous, mut restricted) = (0, 0, 0, 0);
    for (id, account) in rows {
        if !account.active_human() {
            restricted += 1;
            continue;
        }
        let prior: Option<String> = sqlx::query_scalar(
            "SELECT username FROM gitlab_account_imports WHERE source_instance=$1 AND source_user=$2",
        )
        .bind(&options.source_instance).bind(id).fetch_optional(&mut *tx).await?;
        let requested = mappings.get(&id);
        let username = if let Some(prior) = prior {
            ensure!(
                requested.is_none_or(|name| *name == prior),
                "cannot reassign source account {id}"
            );
            account.require_matching_external(&mut tx, &prior).await?;
            previous += 1;
            prior
        } else {
            let target = requested
                .or(account.username.as_ref())
                .with_context(|| format!("source account {id} has no username"))?;
            ensure!(
                access::valid_name(target),
                "source account {id} requires an explicit local username mapping"
            );
            if requested.is_some() {
                account.require_matching_external(&mut tx, target).await?;
                associated += 1;
            } else {
                account.provision(&mut tx, target).await?;
                created += 1;
            }
            sqlx::query("INSERT INTO gitlab_account_imports(source_instance,source_user,username) VALUES ($1,$2,$3)")
                .bind(&options.source_instance).bind(id).bind(target).execute(&mut *tx).await
                .with_context(|| format!("record mapping for source account {id}"))?;
            target.to_owned()
        };
        writeln!(&mut output, "{id}\t{username}").expect("writing to String cannot fail");
    }
    tx.commit().await?;
    print!("{output}");
    eprintln!(
        "Accounts: {created} provisioned, {associated} associated, {previous} previously imported, {restricted} restricted."
    );
    Ok(())
}
