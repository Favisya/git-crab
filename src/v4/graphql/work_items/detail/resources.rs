use super::{ApiRequest, WidgetType, graphql_error, internal};
use crate::v4::graphql::mr_list::{Pagination, Window};
use async_graphql::{
    Context, Object, OutputType, Result, SimpleObject,
    connection::{Connection, Edge, OpaqueCursor},
};
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(super) struct WorkItemWidgetEmailParticipants {
    pub project: Uuid,
    pub issue: i64,
}

#[derive(Clone, Copy)]
pub(super) struct WorkItemWidgetLinkedResources {
    pub project: Uuid,
    pub issue: i64,
}

#[derive(SimpleObject)]
struct EmailParticipantType {
    email: String,
}

#[derive(SimpleObject)]
struct WorkItemLinkedResource {
    url: String,
}

#[Object]
impl WorkItemWidgetEmailParticipants {
    #[graphql(name = "type")]
    pub(super) async fn kind(&self) -> WidgetType {
        WidgetType::EmailParticipants
    }

    async fn email_participants(
        &self,
        ctx: &Context<'_>,
        after: Option<String>,
        before: Option<String>,
        first: Option<i32>,
        last: Option<i32>,
    ) -> Result<Connection<OpaqueCursor<i64>, EmailParticipantType>> {
        let request = ctx.data::<ApiRequest>()?;
        let participants: Vec<(String, bool)> = sqlx::query_as(
            "SELECT e.email, EXISTS(SELECT FROM project_access a
                 WHERE a.id=$2 AND a.actor=$1 AND greatest(a.direct_level,a.group_level)>=20)
             FROM forge_readable_issues($1,$2) i
             JOIN issue_email_participants e ON e.issue_id=i.id
             WHERE i.id=$3 ORDER BY e.id",
        )
        .bind(&request.actor)
        .bind(self.project)
        .bind(self.issue)
        .fetch_all(&request.app.db)
        .await
        .map_err(internal)
        .map_err(graphql_error)?;
        let rows = participants
            .into_iter()
            .map(|(email, can_read)| EmailParticipantType {
                email: if can_read { email } else { masked(&email) },
            })
            .collect();
        page(
            rows,
            Pagination {
                after,
                before,
                first,
                last,
            },
        )
    }
}

// GitLab's deform mask pads a one-character local part and never reveals lengths.
fn masked(email: &str) -> String {
    let Some((local, domain)) = email.rsplit_once('@') else {
        return "*****".into();
    };
    let local: String = local.chars().cycle().take(2).collect();
    let host = match domain.rsplit_once('.') {
        Some((host, tld)) => format!(
            "{}*****.{}**",
            host.chars().next().unwrap_or('*'),
            tld.chars().next().unwrap_or('*')
        ),
        None => format!("{}**", domain.chars().next().unwrap_or('*')),
    };
    format!("{local}*****@{host}")
}

#[Object]
impl WorkItemWidgetLinkedResources {
    #[graphql(name = "type")]
    pub(super) async fn kind(&self) -> WidgetType {
        WidgetType::LinkedResources
    }

    async fn linked_resources(
        &self,
        ctx: &Context<'_>,
        after: Option<String>,
        before: Option<String>,
        first: Option<i32>,
        last: Option<i32>,
    ) -> Result<Connection<OpaqueCursor<i64>, WorkItemLinkedResource>> {
        let request = ctx.data::<ApiRequest>()?;
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT z.url FROM forge_readable_issues($1,$2) i
             JOIN issue_zoom_meetings z ON z.issue_id=i.id WHERE i.id=$3",
        )
        .bind(&request.actor)
        .bind(self.project)
        .bind(self.issue)
        .fetch_all(&request.app.db)
        .await
        .map_err(internal)
        .map_err(graphql_error)?;
        page(
            rows.into_iter()
                .map(|url| WorkItemLinkedResource { url })
                .collect(),
            Pagination {
                after,
                before,
                first,
                last,
            },
        )
    }
}

pub(super) fn page<T: OutputType>(
    rows: Vec<T>,
    pagination: Pagination,
) -> Result<Connection<OpaqueCursor<i64>, T>> {
    let total = rows.len() as i64;
    let (offset, size) = Window::new(pagination)?.bounds(total);
    let mut result = Connection::new(offset > 0, offset + size < total);
    result.edges.extend(
        rows.into_iter()
            .enumerate()
            .skip(offset as usize)
            .take(size as usize)
            .map(|(index, row)| Edge::new(OpaqueCursor(index as i64), row)),
    );
    Ok(result)
}
