//! Input widgets and project-scoped choices for the CE new work item page.
use super::{WorkItemsTypeId, data, detail};
use crate::{
    access::internal,
    v4::{
        self, Project, description_templates,
        graphql::{
            ApiRequest, DENIED,
            boards::label_lists::{LabelObject, cards::CardMilestone},
            graphql_error,
            mr_list::item::LabelConnection,
            personal_access_tokens::{Date, UserId},
            repository::BigInt,
        },
        input::WriteError,
        issues, members, open_repository,
    },
};
use async_graphql::{Context, Enum, Error, ID, InputObject, MaybeUndefined, Result, SimpleObject};
use axum::Json;

#[derive(InputObject)]
pub(in crate::v4::graphql) struct WorkItemWidgetDescriptionInput {
    pub(in crate::v4::graphql) description: Option<String>,
}

#[derive(InputObject)]
struct WorkItemWidgetAssigneesInput {
    assignee_ids: Vec<UserId>,
}

#[derive(InputObject)]
struct WorkItemWidgetLabelsCreateInput {
    label_ids: Vec<ID>,
}

#[derive(InputObject)]
struct WorkItemWidgetMilestoneInput {
    milestone_id: Option<ID>,
}

#[derive(InputObject)]
pub(super) struct WorkItemWidgetStartAndDueDateUpdateInput {
    start_date: MaybeUndefined<Date>,
    due_date: MaybeUndefined<Date>,
}

impl WorkItemWidgetStartAndDueDateUpdateInput {
    pub(super) fn fields(self) -> [Option<Option<String>>; 2] {
        // An omitted endpoint stays unchanged. An explicit null clears it.
        [self.start_date, self.due_date]
            .map(|date| date.map_value(|date| date.0.to_string()).into())
    }
}

pub(super) fn date_error(body: &serde_json::Value) -> Option<String> {
    body["message"]["due_date"][0]
        .as_str()
        .map(|message| format!("Due date {message}"))
}

#[derive(InputObject)]
struct WorkItemWidgetCrmContactsCreateInput {
    contact_ids: Vec<ID>,
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct WorkItemCreateInput {
    title: String,
    namespace_path: ID,
    // Optional source attribution supplied by the CE creation dialog.
    #[graphql(name = "createSource")]
    _create_source: Option<String>,
    work_item_type_id: WorkItemsTypeId,
    confidential: Option<bool>,
    description_widget: Option<WorkItemWidgetDescriptionInput>,
    assignees_widget: Option<WorkItemWidgetAssigneesInput>,
    labels_widget: Option<WorkItemWidgetLabelsCreateInput>,
    milestone_widget: Option<WorkItemWidgetMilestoneInput>,
    start_and_due_date_widget: Option<WorkItemWidgetStartAndDueDateUpdateInput>,
    crm_contacts_widget: Option<WorkItemWidgetCrmContactsCreateInput>,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct WorkItemCreatePayload {
    work_item: Option<detail::WorkItem>,
    errors: Vec<String>,
    client_mutation_id: Option<String>,
}

pub(in crate::v4::graphql) fn global_id(id: &ID, models: &[&str]) -> Result<i64> {
    id.strip_prefix("gid://gitlab/")
        .and_then(|value| value.split_once('/'))
        .filter(|(model, _)| models.contains(model))
        .and_then(|(_, value)| value.parse().ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| Error::new("Invalid global ID"))
}

pub(in crate::v4::graphql) async fn create(
    ctx: &Context<'_>,
    input: WorkItemCreateInput,
) -> Result<WorkItemCreatePayload> {
    let request = ctx.data::<ApiRequest>()?;
    if !input.namespace_path.contains('/') || request.actor.is_empty() {
        return Err(Error::new(DENIED));
    }
    let mut payload = WorkItemCreatePayload {
        work_item: None,
        errors: vec![],
        client_mutation_id: input.client_mutation_id,
    };
    let Some((kind, _, _)) = data::TYPES
        .iter()
        .find(|(_, id, _)| *id == input.work_item_type_id.0)
    else {
        payload.errors.push("Invalid work item type".into());
        return Ok(payload);
    };
    let assignees = input
        .assignees_widget
        .map(|w| w.assignee_ids)
        .unwrap_or_default();
    if assignees.len() > 1 {
        payload.errors.push("Only one assignee is supported".into());
    }
    if input
        .crm_contacts_widget
        .is_some_and(|w| !w.contact_ids.is_empty())
    {
        payload.errors.push("CRM contacts are unavailable".into());
    }
    if !payload.errors.is_empty() {
        return Ok(payload);
    }
    let mut issue = issues::NewIssue::report(
        input.title,
        input.description_widget.and_then(|w| w.description),
        input.confidential.unwrap_or_default(),
    );
    issue.issue_type = Some((*kind).to_owned());
    issue.assignment = members::Assignment::single(assignees.first().map(|user| user.0));
    issue.milestone_id = input
        .milestone_widget
        .and_then(|w| w.milestone_id)
        .map(|id| global_id(&id, &["Milestone"]))
        .transpose()?;
    if let Some(dates) = input.start_and_due_date_widget {
        [issue.start_date, issue.due_date] = dates.fields();
    }
    if let Some(labels) = input.labels_widget {
        issue.label_ids = labels
            .label_ids
            .iter()
            .map(|id| global_id(id, &["ProjectLabel", "GroupLabel"]))
            .collect::<Result<_>>()?;
    }
    match issues::create_report(&request.app, &request.headers, &input.namespace_path, issue).await
    {
        Ok((project, issue)) => {
            payload.work_item = detail::read(ctx, &project.project, &issue.iid.to_string()).await?;
        }
        Err(WriteError::Access(error)) => return Err(graphql_error(error)),
        Err(WriteError::Validation(_, Json(body))) => {
            payload.errors.push(date_error(&body).unwrap_or_else(|| {
                body["message"]
                    .as_str()
                    .or_else(|| body["error"].as_str())
                    .unwrap_or("Invalid work item")
                    .to_owned()
            }))
        }
    }
    Ok(payload)
}

#[derive(SimpleObject)]
struct DescriptionTemplate {
    name: String,
    project_id: BigInt,
    category: &'static str,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct DescriptionTemplateConnection {
    nodes: Vec<DescriptionTemplate>,
}

pub(in crate::v4::graphql) async fn templates(
    ctx: &Context<'_>,
    project: &Project,
) -> Result<DescriptionTemplateConnection> {
    let request = ctx.data::<ApiRequest>()?;
    let mut nodes = vec![];
    if project.code_visible() {
        let (_, repo) = open_repository(&request.app, request.actor.clone(), project.clone())
            .map_err(graphql_error)?;
        for entry in description_templates::entries(&repo, "issues")
            .await
            .map_err(graphql_error)?
        {
            if let Some(name) = entry.name.strip_suffix(".md") {
                nodes.push(DescriptionTemplate {
                    name: name.to_owned(),
                    project_id: BigInt(project.api_id as u64),
                    category: "project",
                });
            }
        }
    }
    Ok(DescriptionTemplateConnection { nodes })
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct TemplateContentInput {
    name: String,
    project_id: BigInt,
    from_namespace: String,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct DescriptionTemplateContent {
    content: String,
}

pub(in crate::v4::graphql) async fn template_content(
    ctx: &Context<'_>,
    input: TemplateContentInput,
) -> Result<Option<DescriptionTemplateContent>> {
    let request = ctx.data::<ApiRequest>()?;
    let (project, repo) =
        v4::readable_repository(&request.app, &request.headers, &input.from_namespace)
            .await
            .map_err(graphql_error)?;
    if project.api_id as u64 != input.project_id.0 {
        return Err(Error::new(DENIED));
    }
    Ok(description_templates::content(&repo, "issues", &input.name)
        .await
        .map_err(graphql_error)?
        .map(|content| DescriptionTemplateContent { content }))
}

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
#[graphql(name = "LabelSearchFieldList")]
pub(in crate::v4::graphql) enum LabelSearchIn {
    Title,
    Description,
}

impl LabelSearchIn {
    pub(in crate::v4::graphql) fn fields(fields: Option<Vec<Self>>) -> (bool, bool) {
        let fields = fields.as_deref().unwrap_or(&[Self::Title]);
        (
            fields.contains(&Self::Title),
            fields.contains(&Self::Description),
        )
    }
}

#[derive(sqlx::FromRow)]
pub(in crate::v4::graphql) struct Label {
    id: i64,
    group_id: Option<i64>,
    name: String,
    color: String,
    description: String,
    archived: bool,
}

impl Label {
    pub(in crate::v4::graphql) fn connection(rows: Vec<Self>) -> LabelConnection {
        LabelConnection::new(
            rows.into_iter()
                .map(|l| {
                    LabelObject::new(l.id, l.group_id, l.name, l.color, l.description, l.archived)
                })
                .collect(),
        )
    }
}

pub(in crate::v4::graphql) async fn labels(
    ctx: &Context<'_>,
    project: &Project,
    search: Option<String>,
    ancestors: bool,
    search_in: Option<Vec<LabelSearchIn>>,
) -> Result<LabelConnection> {
    let request = ctx.data::<ApiRequest>()?;
    if !issues::available(&request.app.db, project.id, &request.actor)
        .await
        .map_err(graphql_error)?
    {
        return Err(Error::new(DENIED));
    }
    let (title, description) = LabelSearchIn::fields(search_in);
    let rows = sqlx::query_as::<_, Label>(
        "SELECT id,group_id,name,color,description,archived FROM project_labels
        WHERE (project_id=$1 OR ($2 AND forge_project_in_group($1,group_id)))
        AND NOT archived AND (($4 AND strpos(lower(name),lower($3))>0)
         OR ($5 AND strpos(lower(description),lower($3))>0)) ORDER BY lower(name),id LIMIT 100",
    )
    .bind(project.id)
    .bind(ancestors)
    .bind(search.unwrap_or_default())
    .bind(title)
    .bind(description)
    .fetch_all(&request.app.db)
    .await
    .map_err(internal)
    .map_err(graphql_error)?;
    Ok(Label::connection(rows))
}

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
pub(in crate::v4::graphql) enum MilestoneStateEnum {
    #[graphql(name = "active")]
    Active,
    #[graphql(name = "closed")]
    Closed,
    #[graphql(name = "all")]
    All,
}

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
pub(in crate::v4::graphql) enum MilestoneSort {
    ExpiredLastDueDateAsc,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct MilestoneConnection {
    pub(in crate::v4::graphql) nodes: Vec<CardMilestone>,
}

pub(in crate::v4::graphql) async fn milestones(
    ctx: &Context<'_>,
    project: &Project,
    title: Option<String>,
    state: Option<MilestoneStateEnum>,
    ancestors: bool,
    first: Option<i32>,
) -> Result<MilestoneConnection> {
    let request = ctx.data::<ApiRequest>()?;
    if !issues::available(&request.app.db, project.id, &request.actor)
        .await
        .map_err(graphql_error)?
    {
        return Err(Error::new(DENIED));
    }
    let state = match state {
        Some(MilestoneStateEnum::Active) => Some("active"),
        Some(MilestoneStateEnum::Closed) => Some("closed"),
        _ => None,
    };
    let rows: Vec<serde_json::Value>=sqlx::query_scalar("SELECT data FROM milestone_details WHERE (project_id=$1 OR ($2 AND forge_project_in_group($1,group_id)))
        AND ($3::text IS NULL OR state=$3) AND strpos(lower(title),lower($4))>0
        ORDER BY (data->>'expired')::boolean, data->>'due_date', id LIMIT $5")
        .bind(project.id).bind(ancestors).bind(state).bind(title.unwrap_or_default()).bind(first.unwrap_or(20).clamp(0,100))
        .fetch_all(&request.app.db).await.map_err(internal).map_err(graphql_error)?;
    let path = format!("{}/{}", project.owner, project.name);
    Ok(MilestoneConnection {
        nodes: rows
            .iter()
            .filter_map(|row| CardMilestone::from_data(&path, row))
            .collect(),
    })
}
