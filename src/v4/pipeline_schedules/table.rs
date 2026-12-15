use super::{
    SELECT, Schedule, StoredVariable, inputs, pipeline_create, qualified_ref, read_lease, variables,
};
use crate::{
    App,
    access::{Permission, WebResult, internal},
    v4::{issues, lifecycle, repository_for},
};
use axum::http::HeaderMap;
use chrono::{DateTime, Utc};
use serde_json::Value;

pub(in crate::v4) use super::inputs::Entry;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::v4) enum Column {
    Id,
    Description,
    Reference,
    NextRunAt,
    CreatedAt,
    UpdatedAt,
}

impl Column {
    pub(in crate::v4) fn key(self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::Description => "description",
            Self::Reference => "ref",
            Self::NextRunAt => "next_run_at",
            Self::CreatedAt => "created_at",
            Self::UpdatedAt => "updated_at",
        }
    }

    fn sql(self) -> &'static str {
        match self {
            Self::Id => "s.id",
            Self::Description => "s.description",
            Self::Reference => "s.reference",
            Self::NextRunAt => "s.next_run_at",
            Self::CreatedAt => "s.created_at",
            Self::UpdatedAt => "s.updated_at",
        }
    }

    fn parse_as(self) -> &'static str {
        match self {
            Self::Id => "bigint",
            Self::Description | Self::Reference => "text",
            Self::NextRunAt | Self::CreatedAt | Self::UpdatedAt => "timestamptz",
        }
    }

    pub(in crate::v4) fn value(self, row: &Schedule) -> Option<String> {
        let timestamp =
            |value: DateTime<Utc>| value.format("%Y-%m-%d %H:%M:%S%.9f +0000").to_string();
        match self {
            Self::Id => None,
            Self::Description => Some(row.description.clone()),
            Self::Reference => Some(row.reference.clone()),
            Self::NextRunAt => Some(timestamp(row.next_run_at)),
            Self::CreatedAt => Some(timestamp(row.created_at)),
            Self::UpdatedAt => Some(timestamp(row.updated_at)),
        }
    }
}

pub(in crate::v4) struct Query {
    pub(in crate::v4) status: Option<bool>,
    pub(in crate::v4) ids: Option<Vec<i64>>,
    pub(in crate::v4) column: Column,
    pub(in crate::v4) ascending: bool,
    pub(in crate::v4) backwards: bool,
    pub(in crate::v4) limit: usize,
    pub(in crate::v4) after: Option<(String, i64)>,
    pub(in crate::v4) before: Option<(String, i64)>,
}

pub(in crate::v4) struct Page {
    pub(in crate::v4) count: i64,
    pub(in crate::v4) rows: Vec<Row>,
    pub(in crate::v4) extra: bool,
}

pub(in crate::v4) struct Row {
    pub(in crate::v4) schedule: Schedule,
    pub(in crate::v4) detail: Detail,
}

pub(in crate::v4) struct Detail {
    pub(in crate::v4) project_path: String,
    pub(in crate::v4) next_run_at: DateTime<Utc>,
    pub(in crate::v4) pipeline: Option<Value>,
    pub(in crate::v4) inputs: Option<Vec<Entry>>,
    pub(in crate::v4) variables: Option<Vec<StoredVariable>>,
    pub(in crate::v4) play: bool,
    pub(in crate::v4) edit: bool,
    pub(in crate::v4) admin: bool,
}

pub(in crate::v4) async fn load(
    app: &App,
    headers: &HeaderMap,
    project: &str,
    query: Query,
) -> WebResult<Page> {
    let (ctx, mut tx) = read_lease(app, headers, project).await?;
    if ctx.permission < Permission::Read {
        return Err(issues::forbidden());
    }
    let writable = ctx.permission >= Permission::Write
        && lifecycle::is_writable(&mut tx, ctx.project.id).await?;
    let project_path = format!("/{}/{}", ctx.project.owner, ctx.project.name);
    let filter = "WHERE s.project_id=$1 AND ($2::boolean IS NULL OR s.active=$2)
        AND ($3::bigint[] IS NULL OR s.id=ANY($3))";
    let count: i64 = sqlx::query_scalar(&format!(
        "SELECT count(*) FROM ci_pipeline_schedules s {filter}"
    ))
    .bind(ctx.project.id)
    .bind(query.status)
    .bind(&query.ids)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let digit = query.column.sql();
    let kind = query.column.parse_as();
    let (after, before) = if query.ascending {
        (">", "<")
    } else {
        ("<", ">")
    };
    let order = if query.ascending != query.backwards {
        "ASC"
    } else {
        "DESC"
    };
    let (after_key, after_id) = query.after.unzip();
    let (before_key, before_id) = query.before.unzip();
    let mut schedules: Vec<Schedule> = sqlx::query_as(&format!(
        "{SELECT} {filter}
         AND ($5::bigint IS NULL OR ({digit},s.id) {after} ($4::text::{kind},$5::bigint))
         AND ($7::bigint IS NULL OR ({digit},s.id) {before} ($6::text::{kind},$7::bigint))
         ORDER BY {digit} {order},s.id {order} LIMIT $8 FOR SHARE OF s"
    ))
    .bind(ctx.project.id)
    .bind(query.status)
    .bind(&query.ids)
    .bind(after_key)
    .bind(after_id)
    .bind(before_key)
    .bind(before_id)
    .bind((query.limit + 1) as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let extra = schedules.len() > query.limit;
    schedules.truncate(query.limit);
    if query.backwards {
        schedules.reverse();
    }
    let repo = if writable && !schedules.is_empty() {
        Some(repository_for(app, ctx.actor.clone(), project).await?.1)
    } else {
        None
    };
    let mut rows = Vec::with_capacity(schedules.len());
    for schedule in schedules {
        let own = schedule.owner == ctx.actor;
        let read_secrets = writable && variables::can_read(&schedule, &ctx.actor, ctx.permission);
        let mut detail = Detail {
            project_path: project_path.clone(),
            next_run_at: schedule.next_run_at,
            pipeline: schedule.last_pipeline.clone(),
            inputs: None,
            variables: None,
            play: false,
            edit: false,
            admin: writable && (ctx.permission >= Permission::Maintain || own),
        };
        if read_secrets {
            detail.inputs = Some(inputs::read(&app.ci_key, ctx.project.id, &schedule)?);
            detail.variables =
                Some(variables::stored(app, &mut tx, ctx.project.id, schedule.id).await?);
        }
        if let Some(repo) = &repo {
            let (name, tag) =
                qualified_ref(&schedule.reference).unwrap_or((&schedule.reference, false));
            detail.play = pipeline_create::ref_allowed(repo, name, tag, ctx.permission).await?;
            detail.edit = detail.play && own;
        }
        rows.push(Row { schedule, detail });
    }
    tx.commit().await.map_err(internal)?;
    Ok(Page { count, rows, extra })
}
