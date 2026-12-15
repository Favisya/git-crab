use super::{ci_job_token_scope::JobCredential, deployments::snapshot, environments, issues};
use crate::{
    App,
    access::{self, Permission, WebError, WebResult, internal},
};
use axum::http::{HeaderMap, StatusCode};
use sqlx::{PgConnection, Postgres, Transaction};

enum Credential {
    Personal([u8; 32]),
    Job(JobCredential),
}

pub(in crate::v4) struct Access {
    pub(in crate::v4) ctx: issues::Context,
    credential: Credential,
}

impl Access {
    pub(in crate::v4) async fn load(
        app: &App,
        headers: &HeaderMap,
        path: &str,
        minimum: Permission,
    ) -> WebResult<Self> {
        let (actor, credential) = if let Some(job) = JobCredential::optional(app, headers).await? {
            (job.actor.clone(), Credential::Job(job))
        } else {
            let (actor, token) = access::authenticated_v4(&app.db, headers).await?;
            (actor, Credential::Personal(token))
        };
        let ctx = environments::authorized_for(app, actor, path, minimum)
            .await
            .map_err(|error| {
                if error.0 == StatusCode::FORBIDDEN {
                    WebError(StatusCode::FORBIDDEN, "403 Forbidden")
                } else {
                    error
                }
            })?;
        Ok(Self { ctx, credential })
    }

    pub(in crate::v4) async fn transaction(
        &self,
        app: &App,
        path: &str,
        minimum: Permission,
    ) -> WebResult<Transaction<'static, Postgres>> {
        if matches!(self.credential, Credential::Personal(_)) && minimum == Permission::Read {
            return snapshot(app).await;
        }
        let mut db = app.db.begin().await.map_err(internal)?;
        self.lock_scope(&mut db, path, minimum).await?;
        self.lock_job(&mut db).await?;
        Ok(db)
    }

    pub(in crate::v4) async fn lock_scope(
        &self,
        db: &mut PgConnection,
        path: &str,
        minimum: Permission,
    ) -> WebResult<Permission> {
        self.lock_permissions(db, path, minimum, true).await
    }

    pub(super) async fn read_transaction(
        &self,
        app: &App,
        path: &str,
        minimum: Permission,
    ) -> WebResult<Transaction<'static, Postgres>> {
        let mut db = app.db.begin().await.map_err(internal)?;
        self.lock_permissions(&mut db, path, minimum, false).await?;
        self.lock_job(&mut db).await?;
        Ok(db)
    }

    async fn lock_permissions(
        &self,
        db: &mut PgConnection,
        path: &str,
        minimum: Permission,
        write: bool,
    ) -> WebResult<Permission> {
        match &self.credential {
            Credential::Personal(token) => {
                access::lock_git_repository(db, self.ctx.project.id).await?;
                let id = self.ctx.project.id;
                let actor = &self.ctx.actor;
                let initial = self.ctx.permission;
                let permission = if write {
                    crate::push_access::lock_level(db, id, actor, initial).await?
                } else {
                    crate::push_access::lock_membership(db, id, actor, initial).await?
                };
                if permission < minimum {
                    return Err(WebError(StatusCode::FORBIDDEN, "403 Forbidden"));
                }
                access::lock_token(db, &self.ctx.actor, token).await?;
                Ok(permission)
            }
            Credential::Job(job) => job.lock_scope(db, path, &self.ctx, minimum, write).await,
        }
    }

    pub(in crate::v4) async fn lock_job(&self, db: &mut PgConnection) -> WebResult<()> {
        if let Credential::Job(job) = &self.credential {
            job.lock_job(db).await?;
        }
        Ok(())
    }
}
