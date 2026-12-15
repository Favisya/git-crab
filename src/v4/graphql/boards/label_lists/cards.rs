use super::{LabelObject, ListObject, graphql_error, internal, window};
use crate::{
    App,
    v4::graphql::{ApiRequest, Time, pipeline_header::PipelineUser, work_items::WorkItemType},
};
use async_graphql::{
    ComplexObject, Context, Enum, Error, ID, InputObject, Result, SimpleObject,
    connection::{self, Connection, Edge, EmptyFields, OpaqueCursor},
};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::Value;
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder, types::Json};

mod movement;
pub(in crate::v4::graphql) use movement::{MoveInput, MovePayload, move_card};

const PAGE_LIMIT: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq, Enum)]
#[graphql(name = "MilestoneWildcardId")]
pub(in crate::v4::graphql) enum MilestoneWildcard {
    Any,
    None,
    Started,
    Upcoming,
}

#[derive(Clone, Copy, PartialEq, Eq, Enum)]
#[graphql(name = "AssigneeWildcardId")]
pub(in crate::v4::graphql) enum AssigneeWildcard {
    Any,
    None,
    Me,
}

#[derive(Clone, Copy, PartialEq, Eq, Enum)]
#[graphql(name = "IssueType")]
enum IssueTypeInput {
    Issue,
    Task,
    Incident,
    TestCase,
}

impl IssueTypeInput {
    fn stored(self) -> &'static str {
        match self {
            Self::Issue => "issue",
            Self::Task => "task",
            Self::Incident => "incident",
            Self::TestCase => "test_case",
        }
    }
}

#[derive(Clone, Default, InputObject)]
#[graphql(name = "NegatedBoardIssueInput")]
struct Negated {
    label_name: Option<Vec<Option<String>>>,
    author_username: Option<String>,
    author_usernames: Option<Vec<String>>,
    my_reaction_emoji: Option<String>,
}

#[derive(Clone, Default, InputObject)]
#[graphql(name = "UnionedIssueFilterInput")]
struct Unioned {
    label_names: Option<Vec<String>>,
    assignee_usernames: Option<Vec<String>>,
    author_usernames: Option<Vec<String>>,
}

#[derive(Clone, Default, InputObject)]
#[graphql(name = "BoardIssueInput")]
pub(in crate::v4::graphql) struct CardFilters {
    label_name: Option<Vec<Option<String>>>,
    milestone_title: Option<String>,
    milestone_wildcard_id: Option<MilestoneWildcard>,
    search: Option<String>,
    iids: Option<Vec<String>>,
    confidential: Option<bool>,
    author_username: Option<String>,
    assignee_username: Option<Vec<Option<String>>>,
    assignee_wildcard_id: Option<AssigneeWildcard>,
    my_reaction_emoji: Option<String>,
    release_tag: Option<String>,
    types: Option<Vec<IssueTypeInput>>,
    work_item_type_ids: Option<Vec<ID>>,
    not: Option<Negated>,
    or: Option<Unioned>,
}

fn present(values: &Option<Vec<Option<String>>>) -> Vec<String> {
    values.iter().flatten().flatten().cloned().collect()
}

impl CardFilters {
    fn append(&self, query: &mut QueryBuilder<'_, Postgres>, actor: &str) -> Result<()> {
        let labels = present(&self.label_name);
        let assignees = present(&self.assignee_username);
        let negated = self.not.as_ref();
        let excludes = negated
            .map(|not| present(&not.label_name))
            .unwrap_or_default();
        let unioned = self.or.as_ref();
        let union_labels = unioned
            .and_then(|any| any.label_names.as_ref())
            .cloned()
            .unwrap_or_default();
        let union_assignees = unioned
            .and_then(|any| any.assignee_usernames.as_ref())
            .cloned()
            .unwrap_or_default();
        let union_authors = unioned
            .and_then(|any| any.author_usernames.as_ref())
            .cloned()
            .unwrap_or_default();
        if [
            &labels,
            &assignees,
            &excludes,
            &union_labels,
            &union_assignees,
            &union_authors,
        ]
        .into_iter()
        .any(|values| values.len() > 100 || values.iter().any(|value| value.len() > 1024))
        {
            return Err(Error::new("Board filters exceed the allowed size"));
        }
        if self.assignee_wildcard_id.is_some() && self.assignee_username.is_some() {
            return Err(Error::new(
                "Choose assignee usernames or an assignee wildcard",
            ));
        }
        if self.types.is_some() && self.work_item_type_ids.is_some() {
            return Err(Error::new("Choose issue types or work item type IDs"));
        }
        query
            .push(" AND i.labels @> ")
            .push_bind(labels)
            .push("::text[]")
            .push(" AND NOT (i.labels && ")
            .push_bind(excludes)
            .push("::text[])");
        if !assignees.is_empty() {
            query
                .push(" AND i.assignee_name=ANY(")
                .push_bind(assignees)
                .push(")");
        }
        match self.assignee_wildcard_id {
            Some(AssigneeWildcard::Me) => {
                query
                    .push(" AND i.assignee_name=")
                    .push_bind(actor.to_owned());
            }
            Some(assignee) => {
                query
                    .push(" AND (i.assignee_id IS NOT NULL)=")
                    .push_bind(assignee == AssigneeWildcard::Any);
            }
            None => (),
        }
        if let Some(search) = self
            .search
            .as_deref()
            .filter(|search| !search.trim().is_empty())
        {
            query
                .push(" AND (strpos(lower(i.title),lower(")
                .push_bind(search.to_owned())
                .push("))>0 OR strpos(lower(i.description),lower(")
                .push_bind(search.to_owned())
                .push("))>0)");
        }
        if let Some(confidential) = self.confidential {
            query.push(" AND i.confidential=").push_bind(confidential);
        }
        if let Some(author) = self.author_username.as_ref() {
            query.push(" AND i.author=").push_bind(author.clone());
        }
        if let Some(not) = negated {
            let mut authors = not.author_usernames.clone().unwrap_or_default();
            authors.extend(not.author_username.clone());
            query
                .push(" AND i.author<>ALL(")
                .push_bind(authors)
                .push(")");
        }
        if !union_labels.is_empty() || !union_assignees.is_empty() || !union_authors.is_empty() {
            query
                .push(" AND (i.labels && ")
                .push_bind(union_labels)
                .push("::text[] OR i.assignee_name=ANY(")
                .push_bind(union_assignees)
                .push(") OR i.author=ANY(")
                .push_bind(union_authors)
                .push("))");
        }
        if let Some(iids) = self.iids.as_ref() {
            let parsed: Vec<i64> = iids
                .iter()
                .map(|iid| iid.parse::<i64>())
                .collect::<std::result::Result<_, _>>()
                .map_err(|_| Error::new("Invalid issue IID"))?;
            query.push(" AND i.iid=ANY(").push_bind(parsed).push(")");
        }
        if let Some(types) = self.types.as_ref() {
            query
                .push(" AND i.issue_type=ANY(")
                .push_bind(types.iter().map(|kind| kind.stored()).collect::<Vec<_>>())
                .push(")");
        }
        if let Some(types) = self.work_item_type_ids.as_ref() {
            let types = types
                .iter()
                .filter_map(|id| match id.as_str() {
                    "gid://gitlab/WorkItems::Type/1" => Some("issue"),
                    "gid://gitlab/WorkItems::Type/2" => Some("incident"),
                    "gid://gitlab/WorkItems::Type/5" => Some("task"),
                    _ => None,
                })
                .collect::<Vec<_>>();
            query
                .push(" AND i.issue_type=ANY(")
                .push_bind(types)
                .push(")");
        }
        if let Some(milestone) = self.milestone_title.as_ref() {
            query
                .push(" AND i.milestone_title=")
                .push_bind(milestone.clone());
        }
        match self.milestone_wildcard_id {
            Some(MilestoneWildcard::Any) => {
                query.push(" AND i.milestone_id IS NOT NULL");
            }
            Some(MilestoneWildcard::None) => {
                query.push(" AND i.milestone_id IS NULL");
            }
            Some(MilestoneWildcard::Started) => {
                query.push(
                    " AND EXISTS (SELECT FROM project_milestones m WHERE m.id=i.milestone_id AND
                    m.state='active' AND m.start_date<=CURRENT_DATE)",
                );
            }
            Some(MilestoneWildcard::Upcoming) => {
                query.push(
                    " AND i.milestone_id=(SELECT m.id FROM project_milestones m
                    WHERE forge_planning_scope(p.id,m.project_id,m.group_id) AND m.state='active'
                    AND m.due_date>CURRENT_DATE ORDER BY m.due_date,m.id LIMIT 1)",
                );
            }
            None => {}
        }
        if let Some(release) = self.release_tag.as_ref() {
            query.push(" AND EXISTS (SELECT FROM release_milestones rm JOIN project_releases r ON r.id=rm.release_id
              WHERE r.project_id=p.id AND rm.milestone_id=i.milestone_id AND r.tag_name=")
                .push_bind(release.clone()).push(")");
        }
        if let Some(reaction) = self.my_reaction_emoji.as_ref() {
            reaction_filter(query, actor, reaction, false);
        }
        if let Some(reaction) = negated.and_then(|filter| filter.my_reaction_emoji.as_ref()) {
            reaction_filter(query, actor, reaction, true);
        }
        Ok(())
    }
}

fn reaction_filter(
    query: &mut QueryBuilder<'_, Postgres>,
    actor: &str,
    reaction: &str,
    exclude: bool,
) {
    query.push(if exclude ^ reaction.eq_ignore_ascii_case("none") {
        " AND NOT EXISTS ("
    } else {
        " AND EXISTS ("
    });
    query
        .push("SELECT FROM issue_awards award WHERE award.issue_id=i.id AND award.username=")
        .push_bind(actor.to_owned());
    if !reaction.eq_ignore_ascii_case("any") && !reaction.eq_ignore_ascii_case("none") {
        query
            .push(" AND award.name=")
            .push_bind(reaction.to_owned());
    }
    query.push(")");
}

#[derive(SimpleObject)]
#[graphql(name = "Milestone")]
pub(in crate::v4::graphql) struct CardMilestone {
    id: ID,
    title: String,
    state: String,
    expired: bool,
    due_date: Option<Time>,
    start_date: Option<Time>,
    web_path: String,
    project_milestone: bool,
}

impl CardMilestone {
    pub(in crate::v4::graphql) fn from_data(project_path: &str, data: &Value) -> Option<Self> {
        let date = |key| {
            NaiveDate::parse_from_str(data[key].as_str()?, "%Y-%m-%d")
                .ok()
                .and_then(|date| date.and_hms_opt(0, 0, 0))
                .map(|date| Time::millis(date.and_utc()))
        };
        let iid = data["iid"].as_i64()?;
        let web_path = match data["group_path"].as_str() {
            Some(path) => format!("/groups/{path}/-/milestones/{iid}"),
            None => format!("/{project_path}/-/milestones/{iid}"),
        };
        Some(Self {
            id: ID(format!("gid://gitlab/Milestone/{}", data["id"].as_i64()?)),
            title: data["title"].as_str()?.to_owned(),
            state: data["state"].as_str()?.to_ascii_uppercase(),
            expired: data["expired"].as_bool().unwrap_or_default(),
            due_date: date("due_date"),
            start_date: date("start_date"),
            web_path,
            project_milestone: data["group_path"].is_null(),
        })
    }
}

#[derive(SimpleObject)]
struct CardLabels {
    nodes: Vec<LabelObject>,
}

#[derive(SimpleObject)]
struct CardAssignees {
    nodes: Vec<PipelineUser>,
}

#[derive(SimpleObject)]
#[graphql(name = "Issue", complex)]
pub(in crate::v4::graphql) struct Card {
    id: ID,
    iid: String,
    title: String,
    title_html: String,
    description: Option<String>,
    confidential: bool,
    author: PipelineUser,
    closed_at: Option<String>,
    due_date: Option<String>,
    time_estimate: i64,
    total_time_spent: i64,
    emails_disabled: bool,
    hidden: bool,
    web_path: String,
    web_url: String,
    relative_position: Option<i64>,
    #[graphql(name = "type")]
    kind: String,
    work_item_type: WorkItemType,
    severity: &'static str,
    milestone: Option<CardMilestone>,
    assignees: CardAssignees,
    labels: CardLabels,
    #[graphql(skip)]
    project_path: String,
}

#[ComplexObject]
impl Card {
    async fn reference(&self, full: Option<bool>) -> String {
        if full.unwrap_or_default() {
            format!("{}#{}", self.project_path, self.iid)
        } else {
            format!("#{}", self.iid)
        }
    }
}

#[derive(Deserialize)]
struct StoredLabel {
    id: i64,
    group_id: Option<i64>,
    name: String,
    color: String,
    description: String,
    archived: bool,
}

#[derive(FromRow)]
struct StoredCard {
    id: i64,
    iid: i64,
    title: String,
    description: Option<String>,
    confidential: bool,
    author_id: i64,
    author: String,
    author_name: String,
    closed_at: Option<DateTime<Utc>>,
    due_date: Option<NaiveDate>,
    position: Option<i64>,
    issue_type: String,
    project_path: String,
    milestone: Option<Value>,
    assignee_id: Option<i64>,
    assignee_name: Option<String>,
    assignee_display_name: Option<String>,
    labels: Json<Vec<StoredLabel>>,
}

impl StoredCard {
    fn card(self, app: &App) -> Card {
        let milestone = self
            .milestone
            .as_ref()
            .and_then(|milestone| CardMilestone::from_data(&self.project_path, milestone));
        let assignee = self
            .assignee_id
            .zip(self.assignee_name)
            .map(|(id, username)| {
                let name = self
                    .assignee_display_name
                    .unwrap_or_else(|| username.clone());
                PipelineUser::account(app, id, username, name)
            });
        let path = format!("{}/-/issues/{}", self.project_path, self.iid);
        Card {
            id: ID(format!("gid://gitlab/Issue/{}", self.id)),
            iid: self.iid.to_string(),
            title_html: crate::web::escape(&self.title),
            title: self.title,
            description: self.description,
            confidential: self.confidential,
            author: PipelineUser::account(app, self.author_id, self.author, self.author_name),
            closed_at: self.closed_at.map(|date| date.to_rfc3339()),
            due_date: self.due_date.map(|date| date.to_string()),
            time_estimate: 0,
            total_time_spent: 0,
            emails_disabled: false,
            hidden: false,
            web_path: format!("/{path}"),
            web_url: format!("{}{path}", app.origin),
            relative_position: self.position,
            kind: self.issue_type.to_ascii_uppercase(),
            work_item_type: WorkItemType::board(&self.issue_type),
            severity: "UNKNOWN",
            milestone,
            assignees: CardAssignees {
                nodes: assignee.into_iter().collect(),
            },
            labels: CardLabels {
                nodes: self
                    .labels
                    .0
                    .into_iter()
                    .map(|l| {
                        LabelObject::new(
                            l.id,
                            l.group_id,
                            l.name,
                            l.color,
                            l.description,
                            l.archived,
                        )
                    })
                    .collect(),
            },
            project_path: self.project_path,
        }
    }
}

const FIELDS: &str = "i.id,i.iid,i.title,i.confidential,i.author_id,i.author,coalesce(author.display_name,author.username) AS author_name,
    CASE WHEN NOT i.description_is_null THEN i.description END AS description,
    i.closed_at,i.due_date,i.issue_type,p.owner || '/' || p.name AS project_path,i.milestone,
    i.assignee_id,i.assignee_name,assigned.display_name AS assignee_display_name,
    (SELECT coalesce(jsonb_agg(jsonb_build_object('id',l.id,'group_id',l.group_id,'name',l.name,
       'color',l.color,'description',l.description,'archived',l.archived) ORDER BY l.name,l.id),'[]'::jsonb)
     FROM issue_labels x JOIN project_labels l ON l.id=x.label_id
     WHERE x.project_id=p.id AND x.issue_iid=i.iid AND forge_planning_scope(p.id,l.project_id,l.group_id)) AS labels";
const ACCOUNT_JOINS: &str = "JOIN accounts author ON author.username=i.author
    LEFT JOIN accounts assigned ON assigned.username=i.assignee_name";
const BOARD_PROJECTS: &str = "JOIN forge_visible_projects($1) p ON p.id=board.project_id OR forge_project_in_group(p.id,board.group_id)
    JOIN LATERAL forge_readable_issues($1,p.id) i ON true
    LEFT JOIN board_issue_positions pos ON pos.board_id=board.id AND pos.issue_id=i.id";
const BOARD_VISIBLE: &str = "(board.group_id IS NULL OR EXISTS(
    SELECT FROM namespaces n WHERE n.id=board.group_id AND
    (n.visibility='public' OR (n.visibility='internal' AND forge_can_read_internal($1))
        OR EXISTS(SELECT FROM namespace_membership g WHERE g.namespace_id=n.id AND g.actor=$1))))";
const LIST_MEMBERSHIP: &str = "((list.kind='closed' AND i.is_closed AND NOT board.hide_closed_list)
    OR (NOT i.is_closed AND (
        (list.kind='label' AND EXISTS(SELECT FROM issue_labels x JOIN project_labels l ON l.id=x.label_id
             WHERE x.project_id=p.id AND x.issue_iid=i.iid AND x.label_id=list.label_id
             AND forge_planning_scope(p.id,l.project_id,l.group_id)))
        OR (list.kind='backlog' AND NOT board.hide_backlog_list AND NOT EXISTS(
             SELECT FROM project_board_lists other JOIN issue_labels x ON x.label_id=other.label_id
             WHERE other.board_id=board.id AND x.project_id=p.id AND x.issue_iid=i.iid)))))";

fn card_query<'a>(
    projection: &'a str,
    actor: &str,
    board_id: i64,
    list_id: i64,
) -> QueryBuilder<'a, Postgres> {
    let mut query = QueryBuilder::new(format!(
        "SELECT {projection} FROM project_board_lists list JOIN project_boards board ON board.id=list.board_id
         {BOARD_PROJECTS} {ACCOUNT_JOINS} WHERE "
    ));
    // The visibility functions reference the first bind regardless of selected filters.
    query
        .push_bind(actor.to_owned())
        .push(" IS NOT NULL AND board.id=")
        .push_bind(board_id)
        .push(" AND list.id=")
        .push_bind(list_id)
        .push(format!(" AND {BOARD_VISIBLE} AND {LIST_MEMBERSHIP}"));
    query
}

async fn stored_card(
    db: &mut PgConnection,
    app: &App,
    actor: &str,
    board: i64,
    issue: i64,
) -> Result<Option<Card>> {
    let row: Option<StoredCard> = sqlx::query_as(&format!(
        "SELECT {FIELDS},pos.position
        FROM project_boards board {BOARD_PROJECTS} {ACCOUNT_JOINS}
        WHERE board.id=$2 AND i.id=$3 AND {BOARD_VISIBLE}"
    ))
    .bind(actor)
    .bind(board)
    .bind(issue)
    .fetch_optional(db)
    .await
    .map_err(|error| graphql_error(internal(error)))?;
    Ok(row.map(|row| row.card(app)))
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct CardCount {
    count: i64,
}

pub(in crate::v4::graphql) type IssueConnection =
    Connection<OpaqueCursor<i64>, Card, CardCount, EmptyFields>;

pub(in crate::v4::graphql) async fn project_issues(
    ctx: &Context<'_>,
    project: uuid::Uuid,
    iid: Option<i64>,
    after: Option<String>,
    first: Option<i32>,
) -> Result<IssueConnection> {
    let request = ctx.data::<ApiRequest>()?;
    connection::query(after,None,first,None, |after: Option<OpaqueCursor<i64>>, _: Option<OpaqueCursor<i64>>, first, _| async move {
        let mut tx = crate::v4::issues::snapshot(&request.app.db).await.map_err(graphql_error)?;
        let db_error = |error| graphql_error(internal(error));
        let total: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM forge_readable_issues($1,$2) WHERE $3::bigint IS NULL OR iid=$3"
        ).bind(&request.actor).bind(project).bind(iid).fetch_one(&mut *tx).await.map_err(db_error)?;
        let (start,end)=window(total,after,None,Some(first.unwrap_or(20).min(PAGE_LIMIT)),None);
        let rows: Vec<StoredCard> = sqlx::query_as(&format!(
            "SELECT {FIELDS},NULL::bigint AS position FROM forge_readable_issues($1,$2) i
             JOIN projects p ON p.id=i.project_id {ACCOUNT_JOINS}
             WHERE $3::bigint IS NULL OR i.iid=$3 ORDER BY i.created_at DESC,i.id DESC LIMIT $4 OFFSET $5"
        )).bind(&request.actor).bind(project).bind(iid).bind(end-start).bind(start)
            .fetch_all(&mut *tx).await.map_err(db_error)?;
        tx.commit().await.map_err(db_error)?;
        Ok::<_, Error>(card_page(&request.app,rows,total,start,end))
    }).await
}

fn card_page(
    app: &App,
    rows: Vec<StoredCard>,
    total: i64,
    start: i64,
    end: i64,
) -> IssueConnection {
    let mut page =
        Connection::with_additional_fields(start > 0, end < total, CardCount { count: total });
    page.edges.extend(
        rows.into_iter()
            .enumerate()
            .map(|(index, card)| Edge::new(OpaqueCursor(start + index as i64 + 1), card.card(app))),
    );
    page
}

#[ComplexObject]
impl ListObject {
    #[graphql(complexity = "20 + child_complexity")]
    async fn issues(
        &self,
        ctx: &Context<'_>,
        filters: Option<CardFilters>,
        after: Option<String>,
        first: Option<i32>,
    ) -> Result<Connection<OpaqueCursor<i64>, Card, CardCount, EmptyFields>> {
        let request = ctx.data::<ApiRequest>()?;
        let filters = filters
            .as_ref()
            .or(self.issue_filters.as_ref())
            .cloned()
            .unwrap_or_default();
        connection::query(
            after,
            None,
            first,
            None,
            |after: Option<OpaqueCursor<i64>>, _: Option<OpaqueCursor<i64>>, first, _| async move {
                let mut tx = crate::v4::issues::snapshot(&request.app.db)
                    .await
                    .map_err(graphql_error)?;
                let mut count = card_query("count(*)", &request.actor, self.board_id, self.list_id);
                filters.append(&mut count, &request.actor)?;
                let total: i64 = count
                    .build_query_scalar()
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(|error| graphql_error(internal(error)))?;
                let (start, end) = window(
                    total,
                    after,
                    None,
                    Some(first.unwrap_or(20).min(PAGE_LIMIT)),
                    None,
                );
                let fields = format!("{FIELDS},pos.position");
                let mut rows = card_query(&fields, &request.actor, self.board_id, self.list_id);
                filters.append(&mut rows, &request.actor)?;
                rows.push(" ORDER BY pos.position NULLS LAST,i.iid,i.id LIMIT ")
                    .push_bind(end - start)
                    .push(" OFFSET ")
                    .push_bind(start);
                let cards: Vec<StoredCard> = rows
                    .build_query_as()
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(|error| graphql_error(internal(error)))?;
                tx.commit()
                    .await
                    .map_err(|error| graphql_error(internal(error)))?;
                Ok::<_, Error>(card_page(&request.app, cards, total, start, end))
            },
        )
        .await
    }
}
