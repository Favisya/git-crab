use anyhow::{Result, ensure};
use clap::ValueEnum;
use sqlx::PgPool;

#[derive(Clone, Copy, ValueEnum)]
pub enum Email {
    Private,
    Primary,
}

#[derive(sqlx::FromRow)]
pub struct Identity {
    username: String,
    pub name: String,
    primary_email: Option<String>,
    use_primary_commit_email: bool,
}

impl Identity {
    pub fn email(&self) -> String {
        effective_email(
            &self.username,
            self.primary_email.as_deref(),
            self.use_primary_commit_email,
        )
    }
}

pub fn effective_email(username: &str, primary_email: Option<&str>, use_primary: bool) -> String {
    if use_primary && let Some(email) = primary_email {
        return email.to_owned();
    }
    format!("{username}@forge.invalid")
}

pub async fn load(db: &PgPool, username: &str) -> sqlx::Result<Identity> {
    sqlx::query_as(
        "SELECT username, coalesce(display_name, username) AS name, coalesce(selected_commit_email,primary_email) AS primary_email,
                use_primary_commit_email FROM accounts WHERE username=$1",
    )
    .bind(username)
    .fetch_one(db)
    .await
}

pub async fn set_email(db: &PgPool, username: &str, email: Email) -> Result<()> {
    let primary = matches!(email, Email::Primary);
    let updated = sqlx::query(
        "UPDATE accounts SET use_primary_commit_email=$2, selected_commit_email=NULL
         WHERE username=$1 AND (NOT $2 OR primary_email IS NOT NULL)",
    )
    .bind(username)
    .bind(primary)
    .execute(db)
    .await?;
    ensure!(
        updated.rows_affected() == 1,
        "unknown account or missing primary email"
    );
    Ok(())
}
