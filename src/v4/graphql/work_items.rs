use super::{
    ApiRequest, Time,
    boards::label_lists::cards::{AssigneeWildcard, MilestoneWildcard},
    graphql_error,
    mr_list::{IssuableSearchableField, SubscriptionStatus},
};
use crate::v4::Project;
use crate::v4::{group_planning::Scope, work_items as data};
use async_graphql::{
    Context, Enum, Error, InputObject, InputValueError, InputValueResult, Interface, Object,
    Result, Scalar, ScalarType, SimpleObject, Value,
};

pub(super) mod create;
pub(super) mod detail;
mod metadata;
pub(super) mod preferences;
pub(super) mod saved_views;
pub(super) use metadata::{
    Metadata, NamespaceAvailableFeatures, NamespacePermissions, NamespacesLinkPaths,
    ProjectNamespaceLinks,
};

const TYPE_ID_PREFIX: &str = "gid://gitlab/WorkItems::Type/";

#[derive(Clone, Copy)]
pub(super) struct WorkItemsTypeId(i64);

#[Scalar(name = "WorkItemsTypeID")]
impl ScalarType for WorkItemsTypeId {
    fn parse(value: Value) -> InputValueResult<Self> {
        let Value::String(value) = value else {
            return Err(InputValueError::expected_type(value));
        };
        value
            .strip_prefix(TYPE_ID_PREFIX)
            .and_then(|id| id.parse().ok())
            .map(Self)
            .ok_or_else(|| InputValueError::custom("Invalid work item type ID"))
    }

    fn to_value(&self) -> Value {
        Value::String(format!("{TYPE_ID_PREFIX}{}", self.0))
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
pub(super) enum IssuableState {
    #[graphql(name = "opened")]
    Opened,
    #[graphql(name = "closed")]
    Closed,
    #[graphql(name = "locked")]
    Locked,
    #[graphql(name = "all")]
    All,
}

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
pub(super) enum ReleaseTagWildcardId {
    None,
    Any,
}

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
pub(super) enum WorkItemSort {
    ClosedAtAsc,
    ClosedAtDesc,
    PopularityAsc,
    PopularityDesc,
    PriorityAsc,
    PriorityDesc,
    RelativePositionAsc,
    UpdatedAsc,
    UpdatedDesc,
    CreatedAsc,
    CreatedDesc,
    TitleAsc,
    TitleDesc,
    LabelPriorityAsc,
    LabelPriorityDesc,
    MilestoneDueAsc,
    MilestoneDueDesc,
    StartDateAsc,
    StartDateDesc,
    DueDateAsc,
    DueDateDesc,
    #[graphql(name = "updated_asc")]
    UpdatedAscLegacy,
    #[graphql(name = "updated_desc")]
    UpdatedDescLegacy,
    #[graphql(name = "created_asc")]
    CreatedAscLegacy,
    #[graphql(name = "created_desc")]
    CreatedDescLegacy,
}

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
enum NegatedMilestoneWildcardId {
    Started,
    Upcoming,
}

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
enum ParentWorkItemWildcardId {
    None,
    Any,
}

#[derive(Clone, InputObject)]
pub(super) struct HierarchyFilterInput {
    parent_ids: Option<Vec<WorkItemId>>,
    include_descendant_work_items: Option<bool>,
    parent_wildcard_id: Option<ParentWorkItemWildcardId>,
}

#[derive(Clone, Copy)]
pub(super) struct WorkItemId(pub(super) i64);

#[Scalar(name = "WorkItemID")]
impl ScalarType for WorkItemId {
    fn parse(value: Value) -> InputValueResult<Self> {
        let Value::String(value) = value else {
            return Err(InputValueError::expected_type(value));
        };
        value
            .strip_prefix("gid://gitlab/WorkItem/")
            .and_then(|id| id.parse().ok())
            .map(Self)
            .ok_or_else(|| InputValueError::custom("Invalid work item ID"))
    }

    fn to_value(&self) -> Value {
        Value::String(format!("gid://gitlab/WorkItem/{}", self.0))
    }
}

#[derive(Clone, Default, InputObject)]
pub(super) struct NegatedWorkItemFilterInput {
    assignee_usernames: Option<Vec<String>>,
    author_username: Option<Vec<String>>,
    label_name: Option<Vec<String>>,
    milestone_title: Option<Vec<String>>,
    milestone_wildcard_id: Option<NegatedMilestoneWildcardId>,
    my_reaction_emoji: Option<String>,
    parent_ids: Option<Vec<WorkItemId>>,
    release_tag: Option<Vec<String>>,
    work_item_type_ids: Option<Vec<WorkItemsTypeId>>,
}

#[derive(Clone, Default, InputObject)]
pub(super) struct UnionedWorkItemFilterInput {
    assignee_usernames: Option<Vec<String>>,
    author_usernames: Option<Vec<String>>,
    label_names: Option<Vec<String>>,
}

#[derive(SimpleObject)]
pub(super) struct Organization {
    pub(super) id: async_graphql::ID,
    pub(super) work_item_types: WorkItemTypeConnection,
}

#[derive(InputObject)]
pub(super) struct NegatedIssueFilterInput {
    assignee_usernames: Option<Vec<String>>,
    author_username: Option<Vec<String>>,
    label_name: Option<Vec<String>>,
    milestone_title: Option<Vec<String>>,
}
impl From<NegatedIssueFilterInput> for NegatedWorkItemFilterInput {
    fn from(value: NegatedIssueFilterInput) -> Self {
        Self {
            assignee_usernames: value.assignee_usernames,
            author_username: value.author_username,
            label_name: value.label_name,
            milestone_title: value.milestone_title,
            ..Default::default()
        }
    }
}

impl From<super::boards::label_lists::cards::Unioned> for UnionedWorkItemFilterInput {
    fn from(value: super::boards::label_lists::cards::Unioned) -> Self {
        Self {
            label_names: value.label_names,
            assignee_usernames: value.assignee_usernames,
            author_usernames: value.author_usernames,
        }
    }
}

#[derive(Default)]
pub(super) struct CountInput {
    pub(super) iid: Option<String>,
    pub(super) exclude_projects: Option<bool>,
    pub(super) search: Option<String>,
    pub(super) state: Option<IssuableState>,
    pub(super) assignee_wildcard_id: Option<AssigneeWildcard>,
    pub(super) assignee_usernames: Option<Vec<String>>,
    pub(super) author_username: Option<String>,
    pub(super) closed_after: Option<Time>,
    pub(super) closed_before: Option<Time>,
    pub(super) confidential: Option<bool>,
    pub(super) created_after: Option<Time>,
    pub(super) created_before: Option<Time>,
    pub(super) due_after: Option<Time>,
    pub(super) due_before: Option<Time>,
    pub(super) label_name: Option<Vec<String>>,
    pub(super) milestone_title: Option<Vec<String>>,
    pub(super) milestone_wildcard_id: Option<MilestoneWildcard>,
    pub(super) my_reaction_emoji: Option<String>,
    pub(super) subscribed: Option<SubscriptionStatus>,
    pub(super) updated_after: Option<Time>,
    pub(super) updated_before: Option<Time>,
    pub(super) work_item_type_ids: Option<Vec<WorkItemsTypeId>>,
    pub(super) crm_organization_id: Option<String>,
    pub(super) crm_contact_id: Option<String>,
    pub(super) release_tag: Option<Vec<String>>,
    pub(super) release_tag_wildcard_id: Option<ReleaseTagWildcardId>,
    pub(super) hierarchy_filters: Option<HierarchyFilterInput>,
    pub(super) search_in: Option<Vec<IssuableSearchableField>>,
    pub(super) not: Option<NegatedWorkItemFilterInput>,
    pub(super) or: Option<UnionedWorkItemFilterInput>,
}

pub(super) struct WorkItemConnection {
    scope: Scope,
    descendants: bool,
    first: i32,
    filters: data::Filters,
    empty: bool,
}

impl WorkItemConnection {
    pub(super) fn new(project: Project, first: Option<i32>, input: CountInput) -> Result<Self> {
        Self::for_scope(Scope::Project(project.id), true, first, input)
    }

    pub(super) fn for_scope(
        scope: Scope,
        descendants: bool,
        first: Option<i32>,
        input: CountInput,
    ) -> Result<Self> {
        let empty =
            input.exclude_projects == Some(true) || input.state == Some(IssuableState::Locked);
        Ok(Self {
            scope,
            descendants,
            first: first.unwrap_or(20).clamp(0, 100),
            empty,
            filters: input.filters()?,
        })
    }
}

impl CountInput {
    pub(super) fn filters(self) -> Result<data::Filters> {
        let input = self;
        let not = input.not.unwrap_or_default();
        let or = input.or.unwrap_or_default();
        if input.subscribed.is_some()
            || input.crm_organization_id.is_some()
            || input.crm_contact_id.is_some()
            || input.release_tag.is_some()
            || input.release_tag_wildcard_id.is_some()
            || input.hierarchy_filters.as_ref().is_some_and(|filter| {
                filter.parent_ids.is_some() || filter.parent_wildcard_id.is_some()
            })
            || not.milestone_wildcard_id.is_some()
            || not.my_reaction_emoji.is_some()
            || not.parent_ids.is_some()
            || not.release_tag.is_some()
            || not.work_item_type_ids.is_some()
        {
            return Err(Error::new("Unsupported work item filter"));
        }
        let iids = input
            .iid
            .as_deref()
            .map(|iid| {
                iid.trim_start_matches('#')
                    .parse()
                    .map_err(|_| Error::new("Invalid work item IID"))
            })
            .transpose()?
            .into_iter()
            .collect();
        let types = input
            .work_item_type_ids
            .filter(|ids| !ids.is_empty())
            .map(|ids| {
                data::TYPES
                    .iter()
                    .filter(|(_, type_id, _)| ids.iter().any(|id| id.0 == *type_id))
                    .map(|(kind, _, _)| (*kind).to_owned())
                    .chain(std::iter::once(String::new()))
                    .collect()
            })
            .unwrap_or_default();
        let assignee_wildcard = input.assignee_wildcard_id.map(|value| {
            match value {
                AssigneeWildcard::None => "None",
                AssigneeWildcard::Any => "Any",
                AssigneeWildcard::Me => "Me",
            }
            .to_owned()
        });
        let milestone_wildcard = input.milestone_wildcard_id.map(|value| {
            match value {
                MilestoneWildcard::Any => "Any",
                MilestoneWildcard::None => "None",
                MilestoneWildcard::Started => "Started",
                MilestoneWildcard::Upcoming => "Upcoming",
            }
            .to_owned()
        });
        let state = match input.state {
            Some(IssuableState::Opened) => Some(false),
            Some(IssuableState::Closed) => Some(true),
            _ => None,
        };
        Ok(data::Filters {
            state,
            iids,
            types,
            assignee_wildcard,
            milestone_wildcard,
            search: input.search,
            search_fields: input
                .search_in
                .unwrap_or_default()
                .into_iter()
                .map(|field| match field {
                    IssuableSearchableField::Title => "title".to_owned(),
                    IssuableSearchableField::Description => "description".to_owned(),
                })
                .collect(),
            author: input.author_username,
            assignees: input.assignee_usernames.unwrap_or_default(),
            labels: input.label_name.unwrap_or_default(),
            milestones: input.milestone_title.unwrap_or_default(),
            confidential: input.confidential,
            reaction: input.my_reaction_emoji,
            created_after: input.created_after.map(|time| time.0),
            created_before: input.created_before.map(|time| time.0),
            updated_after: input.updated_after.map(|time| time.0),
            updated_before: input.updated_before.map(|time| time.0),
            closed_after: input.closed_after.map(|time| time.0),
            closed_before: input.closed_before.map(|time| time.0),
            due_after: input.due_after.map(|time| time.0.date_naive()),
            due_before: input.due_before.map(|time| time.0.date_naive()),
            exclude_labels: not.label_name.unwrap_or_default(),
            exclude_assignees: not.assignee_usernames.unwrap_or_default(),
            exclude_authors: not.author_username.unwrap_or_default(),
            exclude_milestones: not.milestone_title.unwrap_or_default(),
            union_labels: or.label_names.unwrap_or_default(),
            union_assignees: or.assignee_usernames.unwrap_or_default(),
            union_authors: or.author_usernames.unwrap_or_default(),
            ..data::Filters::default()
        })
    }
}

#[derive(SimpleObject)]
pub(super) struct WorkItemTypeConnection {
    nodes: Vec<WorkItemType>,
}

impl WorkItemTypeConnection {
    pub(super) fn project(can_create: bool) -> Self {
        Self::matching(can_create, |_| true)
    }

    fn matching(can_create: bool, include: impl Fn(&str) -> bool) -> Self {
        let mut nodes: Vec<_> = data::TYPES
            .iter()
            .filter(|(kind, _, _)| include(kind))
            .map(|&(kind, id, name)| WorkItemType::new(kind, id, name, can_create))
            .collect();
        nodes.sort_by_key(|item| item.name);
        Self { nodes }
    }
}

impl WorkItemType {
    pub(in crate::v4::graphql) fn board(kind: &str) -> Self {
        let item = Self::for_kind(kind, false);
        Self {
            icon_name: item.icon_name.replacen("work-item-", "issue-type-", 1),
            ..item
        }
    }

    fn for_kind(kind: &str, can_create: bool) -> Self {
        let &(kind, id, name) = data::TYPES
            .iter()
            .find(|(candidate, _, _)| *candidate == kind)
            .unwrap_or(&data::TYPES[0]);
        Self::new(kind, id, name, can_create)
    }

    fn new(kind: &str, id: i64, name: &'static str, can_create: bool) -> Self {
        Self {
            id: WorkItemsTypeId(id),
            name,
            icon_name: format!("work-item-{kind}"),
            archived: false,
            enabled: true,
            can_promote_to_objective: false,
            can_create,
            can_user_create_items: can_create && kind != "ticket",
            is_configurable: kind == "issue",
            is_group_work_item_type: false,
            is_incident_management: kind == "incident",
            is_service_desk: kind == "ticket",
            supports_move_action: kind == "issue",
            supports_roadmap_view: false,
            use_issue_view: kind == "incident",
            visible_in_settings: true,
            is_filterable_board_view: kind != "task",
            is_filterable_list_view: true,
            widget_definitions: WidgetDefinition::for_kind(kind, can_create),
        }
    }
}

#[derive(SimpleObject)]
#[graphql(complex)]
pub(in crate::v4::graphql) struct WorkItemType {
    id: WorkItemsTypeId,
    name: &'static str,
    icon_name: String,
    archived: bool,
    enabled: bool,
    can_promote_to_objective: bool,
    #[graphql(skip)]
    can_create: bool,
    can_user_create_items: bool,
    is_configurable: bool,
    is_group_work_item_type: bool,
    is_incident_management: bool,
    is_service_desk: bool,
    supports_move_action: bool,
    supports_roadmap_view: bool,
    use_issue_view: bool,
    visible_in_settings: bool,
    is_filterable_board_view: bool,
    is_filterable_list_view: bool,
    widget_definitions: Vec<WidgetDefinition>,
}

#[async_graphql::ComplexObject]
impl WorkItemType {
    async fn supported_conversion_types(&self) -> Vec<Self> {
        WorkItemTypeConnection::matching(self.can_create, |kind| kind != "ticket")
            .nodes
            .into_iter()
            .filter(|item| item.id.0 != self.id.0)
            .collect()
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
#[graphql(name = "WorkItemWidgetType")]
pub(super) enum WidgetType {
    CrmContacts,
    ErrorTracking,
    EscalationStatus,
    Severity,
    Assignees,
    Labels,
    Milestone,
    Description,
    Notes,
    AwardEmoji,
    StartAndDueDate,
    Hierarchy,
    CurrentUserTodos,
    Notifications,
    Designs,
    Development,
    EmailParticipants,
    TimeTracking,
    LinkedItems,
    LinkedResources,
    Requester,
    Participants,
}

#[derive(Interface)]
#[graphql(
    name = "WorkItemWidgetDefinition",
    field(name = "type", method = "kind", ty = "&WidgetType")
)]
enum WidgetDefinition {
    Standard(StandardWidget),
    StartAndDueDate(WidgetDefinitionStartAndDueDate),
    Hierarchy(WidgetDefinitionHierarchy),
}

impl WidgetDefinition {
    fn for_kind(kind: &str, can_create: bool) -> Vec<Self> {
        use WidgetType::*;
        let mut widgets = vec![
            Assignees,
            AwardEmoji,
            CrmContacts,
            CurrentUserTodos,
            Description,
        ];
        if matches!(kind, "issue" | "ticket") {
            widgets.push(Designs);
        }
        widgets.extend([Development, EmailParticipants]);
        match kind {
            "issue" => widgets.push(ErrorTracking),
            "incident" => widgets.push(EscalationStatus),
            _ => {}
        }
        widgets.extend([Hierarchy, Labels, LinkedItems]);
        if matches!(kind, "incident" | "task") {
            widgets.push(LinkedResources);
        }
        widgets.extend([Milestone, Notes, Notifications, Participants]);
        if kind == "ticket" {
            widgets.push(Requester);
        }
        widgets.push(if kind == "incident" {
            Severity
        } else {
            StartAndDueDate
        });
        widgets.push(TimeTracking);
        if kind == "issue" {
            widgets.push(LinkedResources);
        }
        let task = kind == "task";
        widgets
            .into_iter()
            .map(|kind| match kind {
                StartAndDueDate => WidgetDefinitionStartAndDueDate {
                    kind,
                    can_roll_up: None,
                }
                .into(),
                Hierarchy => WidgetDefinitionHierarchy {
                    kind,
                    propagates_milestone: None,
                    auto_expand_tree_on_move: None,
                    task,
                    can_create,
                }
                .into(),
                _ => StandardWidget { kind }.into(),
            })
            .collect()
    }
}
#[derive(SimpleObject)]
#[graphql(name = "WorkItemWidgetDefinitionType")]
struct StandardWidget {
    #[graphql(name = "type")]
    kind: WidgetType,
}

#[derive(SimpleObject)]
#[graphql(name = "WorkItemWidgetDefinitionStartAndDueDate")]
struct WidgetDefinitionStartAndDueDate {
    #[graphql(name = "type")]
    kind: WidgetType,
    can_roll_up: Option<bool>,
}

#[derive(SimpleObject)]
#[graphql(name = "WorkItemWidgetDefinitionHierarchy", complex)]
struct WidgetDefinitionHierarchy {
    #[graphql(name = "type")]
    kind: WidgetType,
    propagates_milestone: Option<bool>,
    auto_expand_tree_on_move: Option<bool>,
    #[graphql(skip)]
    task: bool,
    #[graphql(skip)]
    can_create: bool,
}

// Resolve on demand. Every parent and child type has its own hierarchy definition.
#[async_graphql::ComplexObject]
impl WidgetDefinitionHierarchy {
    async fn allowed_child_types(&self) -> WorkItemTypeConnection {
        WorkItemTypeConnection::matching(self.can_create, |kind| !self.task && kind == "task")
    }

    async fn allowed_parent_types(&self) -> WorkItemTypeConnection {
        WorkItemTypeConnection::matching(self.can_create, |kind| self.task && kind != "task")
    }
}

#[Object]
impl WorkItemConnection {
    async fn nodes(&self, ctx: &Context<'_>) -> Result<Vec<detail::WorkItem>> {
        if self.empty || self.first == 0 {
            return Ok(Vec::new());
        }
        let request = ctx.data::<ApiRequest>()?;
        let mut query = self
            .filters
            .matching(
                "SELECT p.api_id,i.iid",
                &request.actor,
                self.scope,
                self.descendants,
                true,
            )
            .map_err(graphql_error)?;
        query
            .push(" ORDER BY i.created_at DESC,i.id DESC LIMIT ")
            .push_bind(self.first);
        let matches: Vec<(i64, i64)> = query
            .build_query_as()
            .fetch_all(&request.app.db)
            .await
            .map_err(crate::access::internal)
            .map_err(graphql_error)?;
        // IIDs are unique within each project. Read each project's
        // metadata and visible details once, then restore the original order.
        let mut projects = std::collections::BTreeMap::<i64, Vec<i64>>::new();
        for &(project, iid) in &matches {
            projects.entry(project).or_default().push(iid);
        }
        let mut items = std::collections::HashMap::new();
        for (id, iids) in projects {
            let project = crate::v4::find_from(
                &request.app,
                &request.actor,
                &id.to_string(),
                crate::v4::VISIBLE_PROJECTS,
            )
            .await
            .map_err(graphql_error)?;
            let rows = data::details(&request.app, &request.actor, project.id, &iids)
                .await
                .map_err(graphql_error)?;
            let tracker = crate::v4::integrations::tracker::load(&request.app, &project)
                .await
                .map_err(graphql_error)?;
            for row in rows {
                items.insert(
                    (id, row.row.iid),
                    detail::WorkItem::new(request, &project, row, tracker.as_ref()),
                );
            }
        }
        Ok(matches.iter().filter_map(|key| items.remove(key)).collect())
    }

    async fn count(&self, ctx: &Context<'_>, limit: Option<i32>) -> Result<i32> {
        if limit.is_some_and(|n| n <= 0) {
            return Err(Error::new("Work item count limit must be positive"));
        }
        if self.empty {
            return Ok(0);
        }
        let request = ctx.data::<ApiRequest>()?;
        data::count(
            &request.app,
            &request.actor,
            self.scope,
            &self.filters,
            self.descendants,
            // CE returns one extra match when more results exist than requested.
            limit.map(|n| n.saturating_add(1)),
        )
        .await
        .map_err(graphql_error)
    }
}
