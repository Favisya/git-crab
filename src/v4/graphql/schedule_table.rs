use super::{ApiRequest, PipelineSchedule, graphql_error, pipeline_schedules};
use async_graphql::{
    Context, Enum, Error, ID, Result, SimpleObject,
    connection::{self, Connection, CursorType, Edge},
};
use axum::http::StatusCode;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::DateTime;
use pipeline_schedules::table::{self, Column};

#[derive(Enum, Clone, Copy, Eq, PartialEq)]
pub(super) enum PipelineScheduleStatus {
    Active,
    Inactive,
}

#[derive(Enum, Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum PipelineScheduleSort {
    #[default]
    IdDesc,
    IdAsc,
    DescriptionDesc,
    DescriptionAsc,
    RefDesc,
    RefAsc,
    NextRunAtDesc,
    NextRunAtAsc,
    CreatedAtDesc,
    CreatedAtAsc,
    UpdatedAtDesc,
    UpdatedAtAsc,
}

impl PipelineScheduleSort {
    fn order(self) -> (Column, bool) {
        use PipelineScheduleSort::*;

        match self {
            IdDesc => (Column::Id, false),
            IdAsc => (Column::Id, true),
            DescriptionDesc => (Column::Description, false),
            DescriptionAsc => (Column::Description, true),
            RefDesc => (Column::Reference, false),
            RefAsc => (Column::Reference, true),
            NextRunAtDesc => (Column::NextRunAt, false),
            NextRunAtAsc => (Column::NextRunAt, true),
            CreatedAtDesc => (Column::CreatedAt, false),
            CreatedAtAsc => (Column::CreatedAt, true),
            UpdatedAtDesc => (Column::UpdatedAt, false),
            UpdatedAtAsc => (Column::UpdatedAt, true),
        }
    }
}

pub(super) struct ScheduleCursor {
    id: i64,
    primary: Option<(String, String)>,
}

impl ScheduleCursor {
    fn boundary(self, column: Column) -> Result<(String, i64)> {
        let valid = |key: &str, value: &str| {
            key == column.key()
                && match column {
                    Column::Id => false,
                    Column::Description | Column::Reference => !value.contains('\0'),
                    _ => DateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f %z").is_ok(),
                }
        };
        match self.primary {
            Some((key, value)) if valid(&key, &value) => Ok((value, self.id)),
            None if column == Column::Id => Ok((self.id.to_string(), self.id)),
            _ => Err(Error::new("Invalid pipeline schedule cursor")),
        }
    }
}

impl CursorType for ScheduleCursor {
    type Error = &'static str;

    fn decode_cursor(encoded: &str) -> std::result::Result<Self, Self::Error> {
        let invalid = "Invalid pipeline schedule cursor";
        let bytes = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| invalid)?;
        let mut fields: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(&bytes).map_err(|_| invalid)?;
        let id = fields
            .remove("id")
            .ok_or(invalid)?
            .parse()
            .map_err(|_| invalid)?;
        if id <= 0 || fields.len() > 1 {
            return Err(invalid);
        }
        Ok(Self {
            id,
            primary: fields.into_iter().next(),
        })
    }

    fn encode_cursor(&self) -> String {
        let json = match &self.primary {
            Some((key, value)) => format!(
                "{{\"{key}\":{},\"id\":\"{}\"}}",
                serde_json::to_string(value).expect("a string is valid JSON"),
                self.id,
            ),
            None => format!("{{\"id\":\"{}\"}}", self.id),
        };
        URL_SAFE_NO_PAD.encode(json)
    }
}

#[derive(SimpleObject)]
pub(super) struct ScheduleCount {
    count: i64,
}

pub(super) type ScheduleConnection = Connection<ScheduleCursor, PipelineSchedule, ScheduleCount>;

#[derive(SimpleObject)]
pub(super) struct ProjectPlanLimits {
    pub(super) ci_pipeline_schedules: Option<i32>,
}

pub(super) struct PageRequest {
    pub(super) status: Option<PipelineScheduleStatus>,
    pub(super) ids: Option<Vec<ID>>,
    pub(super) sort: Option<PipelineScheduleSort>,
    pub(super) after: Option<String>,
    pub(super) before: Option<String>,
    pub(super) first: Option<i32>,
    pub(super) last: Option<i32>,
}

impl PageRequest {
    pub(super) async fn load(
        self,
        ctx: &Context<'_>,
        project: i64,
    ) -> Result<Option<ScheduleConnection>> {
        let request = ctx.data::<ApiRequest>()?;
        if request.actor.is_empty() {
            return Ok(None);
        }
        let (column, ascending) = self.sort.unwrap_or_default().order();
        if self.ids.as_ref().is_some_and(|ids| ids.len() > 100) {
            return Err(Error::new("Too many schedule IDs"));
        }
        let ids = self.ids.filter(|ids| !ids.is_empty()).map(|items| {
            items
                .into_iter()
                .filter_map(|id| {
                    id.as_str()
                        .strip_prefix(super::SCHEDULE_ID_PREFIX)
                        .unwrap_or(id.as_str())
                        .parse::<i64>()
                        .ok()
                        .filter(|id| *id > 0)
                })
                .collect::<Vec<_>>()
        });
        let project = project.to_string();
        let present = |cursor: Option<String>| cursor.filter(|value| !value.is_empty());
        connection::query_with(present(self.after), present(self.before), self.first, self.last,
            |after: Option<ScheduleCursor>, before: Option<ScheduleCursor>, first, last| async move {
                let has_after = after.is_some();
                let has_before = before.is_some();
                let backwards = last.is_some() && first.is_none();
                let query = table::Query {
                    status: self.status.map(|status| status == PipelineScheduleStatus::Active),
                    ids,
                    column,
                    ascending,
                    backwards,
                    limit: first.or(last).unwrap_or(100).min(100),
                    after: after.map(|cursor| cursor.boundary(column)).transpose()?,
                    before: before.map(|cursor| cursor.boundary(column)).transpose()?,
                };
                let page = match table::load(&request.app, &request.headers, &project, query).await {
                    Ok(page) => page,
                    Err(error) if matches!(error.0, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND) => return Ok(None),
                    Err(error) => return Err(graphql_error(error)),
                };
                let mut result = Connection::with_additional_fields(
                    has_after || (backwards && page.extra),
                    has_before || (!backwards && page.extra),
                    ScheduleCount { count: page.count },
                );
                result.edges.extend(page.rows.into_iter().map(|row| {
                    let cursor = ScheduleCursor {
                        id: row.schedule.id,
                        primary: column.value(&row.schedule).map(|value| (column.key().to_owned(), value)),
                    };
                    let mut schedule = PipelineSchedule::from(row.schedule);
                    schedule.table = Some(row.detail);
                    Edge::new(cursor, schedule)
                }));
                Ok::<_, Error>(Some(result))
            }
        ).await
    }
}
