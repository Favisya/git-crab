use super::bad_request;
use crate::{
    access::{WebResult, internal},
    ci::artifact_expiry,
};
use sqlx::PgConnection;

pub(super) async fn change(
    conn: &mut PgConnection,
    keep: Option<bool>,
    expiry: Option<&str>,
) -> WebResult<()> {
    if let Some(duration) = expiry {
        artifact_expiry::seconds(duration)
            .map_err(|_| bad_request("default_artifacts_expire_in is not a correct duration"))?;
    }
    if keep.is_some() || expiry.is_some() {
        sqlx::query(
            "UPDATE ci_artifact_settings SET keep_latest_artifact=coalesce($1,keep_latest_artifact),
             default_artifacts_expire_in=coalesce($2,default_artifacts_expire_in) WHERE singleton",
        )
        .bind(keep)
        .bind(expiry)
        .execute(conn)
        .await
        .map_err(internal)?;
    }
    Ok(())
}
