use super::super::input::Input;
use crate::{
    App,
    access::{WebResult, identify_v4, internal, missing},
};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Issue,
    Review,
    Wiki,
}
impl Kind {
    fn name(&self) -> &'static str {
        match self {
            Self::Issue => "issue",
            Self::Review => "review",
            Self::Wiki => "wiki",
        }
    }
}
#[derive(Deserialize)]
pub(super) struct Visit {
    project_id: i64,
    kind: Kind,
    target_number: i64,
}

pub(super) async fn record(
    State(app): State<App>,
    headers: HeaderMap,
    Input(visit): Input<Visit>,
) -> WebResult<StatusCode> {
    let actor = identify_v4(&app.db, &headers).await?;
    let mut tx = app.db.begin().await.map_err(internal)?;
    sqlx::query("SELECT FROM accounts WHERE username=$1 FOR UPDATE")
        .bind(&actor)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let kind = visit.kind.name();
    let pid: Uuid = sqlx::query_scalar(
        "SELECT p.id FROM projects p WHERE p.api_id=$1
      AND EXISTS (SELECT FROM forge_recent_item($2,p.id,$3,$4))",
    )
    .bind(visit.project_id)
    .bind(&actor)
    .bind(kind)
    .bind(visit.target_number)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    sqlx::query("DELETE FROM recently_viewed_items x WHERE x.username=$1 AND x.kind=$2 AND NOT EXISTS
        (SELECT FROM recently_viewed_items y WHERE y.username=$1 AND y.kind=$2 AND y.viewed_at > now()-interval '7 days')")
        .bind(&actor).bind(kind).execute(&mut *tx).await.map_err(internal)?;
    sqlx::query("INSERT INTO recently_viewed_items(username,project_id,kind,target_number) VALUES($1,$2,$3,$4)
       ON CONFLICT(username,kind,project_id,target_number) DO UPDATE SET viewed_at=clock_timestamp()")
        .bind(&actor).bind(pid).bind(kind).bind(visit.target_number).execute(&mut *tx).await.map_err(internal)?;
    sqlx::query("DELETE FROM recently_viewed_items WHERE username=$1 AND kind=$2 AND (project_id,target_number) IN
       (SELECT project_id,target_number FROM recently_viewed_items WHERE username=$1 AND kind=$2 ORDER BY viewed_at DESC,project_id,target_number OFFSET 100)")
        .bind(actor).bind(kind).execute(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn list(State(app): State<App>, headers: HeaderMap) -> WebResult<Json<Value>> {
    let actor = identify_v4(&app.db, &headers).await?;
    let data=sqlx::query_scalar("WITH recent AS
       (SELECT x.*,max(viewed_at) OVER(PARTITION BY kind) AS last_visit FROM recently_viewed_items x WHERE x.username=$1),
       latest AS (SELECT r.kind,r.viewed_at,x.title,x.project_path,x.suffix FROM recent r
         JOIN LATERAL forge_recent_item($1,r.project_id,r.kind,r.target_number) x ON true
         WHERE r.last_visit>now()-interval '7 days' ORDER BY r.viewed_at DESC,r.kind,r.project_id,r.target_number LIMIT 10)
       SELECT coalesce(jsonb_agg(to_jsonb(latest) ORDER BY viewed_at DESC,kind,project_path,suffix),'[]'::jsonb) FROM latest")
        .bind(actor).fetch_one(&app.db).await.map_err(internal)?;
    Ok(Json(data))
}
