use crate::import_export::{read_rows, records};
use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::Value;
use sqlx::PgConnection;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use uuid::Uuid;

pub fn mapping(path: &Path) -> Result<BTreeMap<i64, String>> {
    let users = records::users(path)?;
    ensure!(
        users.values().collect::<BTreeSet<_>>().len() == users.len(),
        "multiple source accounts map to the same local user"
    );
    Ok(users)
}

#[derive(Deserialize, Default)]
struct User {
    id: Option<i64>,
    state: Option<String>,
    bot: Option<bool>,
}
#[derive(Deserialize)]
pub(crate) struct Export {
    #[serde(default)]
    forge_import_restricted: bool,
    source_type: Option<String>,
    source_id: Option<i64>,
    id: Option<i64>,
    user_id: Option<i64>,
    user: Option<User>,
    access_level: Option<i32>,
    state: Option<Value>,
    requested_at: Option<Value>,
    expires_at: Option<Value>,
    invite_token: Option<Value>,
    invite_email: Option<Value>,
    invite_accepted_at: Option<Value>,
    ldap: Option<bool>,
    r#override: Option<bool>,
    member_role_id: Option<Value>,
}
impl Export {
    pub(crate) fn eligible(&self, allow_owner: bool) -> bool {
        !self.forge_import_restricted
            && self.user_id.is_some_and(|id| id > 0)
            && self.user.as_ref().is_none_or(|u| {
                u.id.is_none_or(|id| Some(id) == self.user_id)
                    && u.state.as_deref().is_none_or(|s| s == "active")
                    && u.bot != Some(true)
            })
            && (matches!(self.access_level, Some(20 | 30 | 40))
                || (allow_owner && self.access_level == Some(50)))
            && self
                .state
                .as_ref()
                .is_none_or(|s| s.as_i64() == Some(0) || s.as_str() == Some("active"))
            && self.requested_at.is_none()
            && self.invite_token.is_none()
            && (self.invite_email.is_none() || self.invite_accepted_at.is_some())
            && self.ldap != Some(true)
            && self.r#override != Some(true)
            && self.member_role_id.is_none()
    }

    pub(crate) fn personal_owner(&self) -> Option<i64> {
        self.user_id.filter(|_| {
            self.access_level == Some(50) && self.expires_at.is_none() && self.eligible(true)
        })
    }
}
enum Candidate {
    Restricted,
    Unmapped,
    Mapped {
        source_user: i64,
        username: String,
        level: i32,
        expires_at: Option<NaiveDate>,
    },
}
#[derive(Default)]
pub struct Batch {
    foreign: usize,
    entries: BTreeMap<i64, Candidate>,
}
#[derive(Default)]
pub struct Budget {
    bytes: u64,
    rows: usize,
}
impl Batch {
    pub fn read(
        path: &Path,
        source: i64,
        group: bool,
        users: &BTreeMap<i64, String>,
        budget: &mut Budget,
    ) -> Result<Self> {
        let meta = fs::symlink_metadata(path)?;
        budget.bytes += meta.len();
        ensure!(
            meta.is_file() && budget.bytes <= 64 * 1024 * 1024,
            "expected regular membership files totaling at most 64 MiB"
        );
        let mut batch = Self::default();
        let kind = if group { "Namespace" } else { "Project" };
        read_rows(path, |line, _| {
            budget.rows += 1;
            ensure!(
                budget.rows <= 50_000,
                "more than 50,000 memberships in export"
            );
            let member: Export = serde_json::from_slice(line)?;
            if member.source_id != Some(source) || member.source_type.as_deref() != Some(kind) {
                batch.foreign += 1;
                return Ok(());
            }
            let id = member
                .id
                .filter(|id| *id > 0)
                .context("scoped membership has no positive ID")?;
            let candidate = if !member.eligible(group) {
                Candidate::Restricted
            } else if let (Some(source_user), Some(level)) = (member.user_id, member.access_level) {
                match users.get(&source_user) {
                    Some(user) => Candidate::Mapped {
                        source_user,
                        username: user.clone(),
                        level,
                        expires_at: member
                            .expires_at
                            .map(serde_json::from_value)
                            .transpose()
                            .context(
                                "expected a GitLab membership expiration date in YYYY-MM-DD format",
                            )?,
                    },
                    None => Candidate::Unmapped,
                }
            } else {
                Candidate::Restricted
            };
            ensure!(
                batch.entries.insert(id, candidate).is_none(),
                "duplicate source membership {id}"
            );
            Ok(())
        })?;
        Ok(batch)
    }
}
#[derive(Default)]
pub struct Report {
    imported: usize,
    previous: usize,
    local: usize,
    foreign: usize,
    restricted: usize,
    expired: usize,
    unmapped: usize,
}
impl Report {
    pub fn print(&self) {
        println!(
            "Memberships: {} imported, {} previously imported, {} existing direct roles preserved, {} foreign, {} restricted or unsupported, {} unmapped, {} expired.",
            self.imported,
            self.previous,
            self.local,
            self.foreign,
            self.restricted,
            self.unmapped,
            self.expired
        );
    }
}
pub enum Target {
    Group(i64),
    Project(Uuid),
}

pub async fn apply(
    conn: &mut PgConnection,
    target: Target,
    source: i64,
    batch: Batch,
    report: &mut Report,
) -> Result<()> {
    let (group, project) = match target {
        Target::Group(id) => (Some(id), None),
        Target::Project(id) => (None, Some(id)),
    };
    // An unchanged receipt stays valid even when its source grant has since expired.
    #[derive(sqlx::FromRow)]
    struct Receipt {
        source_member: i64,
        source_container: i64,
        source_user: i64,
        username: String,
        access_level: i32,
        expires_at: Option<NaiveDate>,
    }
    let today: NaiveDate =
        sqlx::query_scalar("SELECT (statement_timestamp() AT TIME ZONE 'UTC')::date")
            .fetch_one(&mut *conn)
            .await?;
    let receipts: Vec<Receipt> = sqlx::query_as(
        "SELECT source_member,source_container,source_user,username,access_level,expires_at
         FROM gitlab_member_imports WHERE namespace_id=$1 OR project_id=$2",
    )
    .bind(group)
    .bind(project)
    .fetch_all(&mut *conn)
    .await?;
    let mut previous = BTreeMap::new();
    for receipt in receipts {
        ensure!(
            receipt.source_container == source,
            "target already has memberships from a different source"
        );
        previous.insert(receipt.source_member, receipt);
    }
    report.foreign += batch.foreign;
    for (member, candidate) in batch.entries {
        let (user, name, level, expires_at) = match candidate {
            Candidate::Restricted => {
                ensure!(
                    !previous.contains_key(&member),
                    "membership {member} changed eligibility after import; review the local grant"
                );
                report.restricted += 1;
                continue;
            }
            Candidate::Unmapped => {
                report.unmapped += 1;
                continue;
            }
            Candidate::Mapped {
                source_user,
                username,
                level,
                expires_at,
            } => (source_user, username, level, expires_at),
        };
        if let Some(old) = previous.get(&member) {
            ensure!(
                (
                    old.source_user,
                    &old.username,
                    old.access_level,
                    old.expires_at
                ) == (user, &name, level, expires_at),
                "membership {member} changed since import; review the local grant"
            );
            report.previous += 1;
            continue;
        }
        if expires_at.is_some_and(|day| day <= today) {
            report.expired += 1;
            continue;
        }
        let added=match target {
            Target::Group(id)=>sqlx::query("INSERT INTO group_members(namespace_id,username,access_level,expires_at) VALUES($1,$2,$3,$4)
                 ON CONFLICT(namespace_id,username) DO UPDATE SET access_level=excluded.access_level,expires_at=excluded.expires_at
                 WHERE NOT forge_membership_active(group_members.expires_at)")
                .bind(id).bind(&name).bind(level).bind(expires_at).execute(&mut *conn).await?,
            Target::Project(id)=>{
                let role=match level {20=>"reader",30=>"writer",40=>"maintainer",_=>bail!("unsupported project level")};
                sqlx::query("INSERT INTO members(project_id,username,role,expires_at) SELECT $1,$2,$3,$4
                    WHERE NOT EXISTS(SELECT FROM projects p JOIN namespaces n ON n.id=p.namespace_id WHERE p.id=$1 AND n.personal_owner=$2)
                    ON CONFLICT(project_id,username) DO UPDATE SET role=excluded.role,expires_at=excluded.expires_at
                    WHERE NOT forge_membership_active(members.expires_at)")
                    .bind(id).bind(&name).bind(role).bind(expires_at).execute(&mut *conn).await?
            }
        };
        sqlx::query("INSERT INTO gitlab_member_imports(namespace_id,project_id,source_container,source_member,source_user,username,access_level,expires_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
            .bind(group).bind(project).bind(source).bind(member).bind(user).bind(&name).bind(level).bind(expires_at).execute(&mut *conn).await.context("record mapped membership; each local account must have one source membership per target")?;
        if added.rows_affected() == 1 {
            report.imported += 1;
        } else {
            report.local += 1;
        }
    }
    Ok(())
}

#[derive(clap::Args)]
pub struct ProjectOptions {
    #[command(flatten)]
    target: crate::import_export::Options,
    /// TSV mapping source user IDs to existing local accounts.
    #[arg(long)]
    users: std::path::PathBuf,
}
pub async fn project(db: &sqlx::PgPool, options: ProjectOptions) -> Result<()> {
    let target = options.target;
    let users = mapping(&options.users)?;
    let batch = Batch::read(
        &target.source,
        target.source_project,
        false,
        &users,
        &mut Budget::default(),
    )?;
    let mut tx = db.begin().await?;
    crate::v4::groups::lock(&mut tx)
        .await
        .map_err(|err| anyhow::anyhow!(err.1))?;
    let id = target.target(&mut tx).await?;
    let mut report = Report::default();
    apply(
        &mut tx,
        Target::Project(id),
        target.source_project,
        batch,
        &mut report,
    )
    .await?;
    tx.commit().await?;
    report.print();
    Ok(())
}
