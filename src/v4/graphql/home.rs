//! Data for the GitLab CE personal homepage.
use super::{
    ApiRequest, DENIED, ProjectObject, Time,
    blob_merge_requests::State,
    boards::label_lists::cards::Card,
    graphql_error,
    mr_list::{
        self, MergeRequestConnection, MergeRequestId, MergeRequestObject, MergeRequestReviewState,
        Sort,
    },
    work_items::detail::{self, WorkItem},
};
use crate::v4::{
    Project, READABLE_PROJECTS,
    dashboard::{
        home_reviews,
        recent::{self, Kind},
    },
    find_from,
};
use async_graphql::{Context, Error, ID, Result, SimpleObject, Union};
use axum::http::StatusCode;

#[derive(SimpleObject)]
pub(super) struct ProjectNamespace {
    id: ID,
    name: String,
}

impl From<&Project> for ProjectNamespace {
    fn from(project: &Project) -> Self {
        let model = if project.namespace_kind == "group" {
            "Group"
        } else {
            "Namespaces::UserNamespace"
        };
        Self {
            id: ID(format!("gid://gitlab/{model}/{}", project.namespace_id)),
            name: project.namespace_name.clone(),
        }
    }
}

#[derive(SimpleObject)]
struct WikiPage {
    id: ID,
    title: String,
    web_url: String,
}

#[derive(Union)]
enum RecentlyViewedItemType {
    WorkItem(Box<WorkItem>),
    Issue(Box<Card>),
    MergeRequest(Box<MergeRequestObject>),
    WikiPage(WikiPage),
}

#[derive(SimpleObject)]
pub(super) struct RecentlyViewedItem {
    viewed_at: Time,
    item: RecentlyViewedItemType,
}

pub(super) async fn recent(ctx: &Context<'_>, username: &str) -> Result<Vec<RecentlyViewedItem>> {
    let request = ctx.data::<ApiRequest>()?;
    if request.actor.is_empty() || request.actor != username {
        return Err(Error::new(DENIED));
    }
    let visits = recent::items(&request.app, username)
        .await
        .map_err(graphql_error)?;
    let mut rows = Vec::with_capacity(visits.len());
    for visit in visits {
        let project = match find_from(
            &request.app,
            username,
            &visit.project_path,
            READABLE_PROJECTS,
        )
        .await
        {
            Ok(project) => project,
            Err(error) if error.0 == StatusCode::NOT_FOUND => continue,
            Err(error) => return Err(graphql_error(error)),
        };
        let iid = visit.target_number.to_string();
        let item = match visit.kind {
            Kind::Issue => {
                let Some(item) = detail::read(ctx, &project, &iid).await? else {
                    continue;
                };
                RecentlyViewedItemType::WorkItem(Box::new(item))
            }
            Kind::Review => {
                let Some(review) = mr_list::by_iid(ctx, &ProjectObject::new(project), &iid).await?
                else {
                    continue;
                };
                RecentlyViewedItemType::MergeRequest(Box::new(review))
            }
            Kind::Wiki => RecentlyViewedItemType::WikiPage(WikiPage {
                id: ID(format!("gid://gitlab/WikiPage/{iid}")),
                title: visit.title,
                web_url: format!("/{}{}", visit.project_path, visit.suffix),
            }),
        };
        rows.push(RecentlyViewedItem {
            viewed_at: Time::millis(visit.viewed_at),
            item,
        });
    }
    Ok(rows)
}

pub(super) enum Reviews {
    Authored(bool),
    Requested(Option<Vec<MergeRequestReviewState>>),
}

pub(super) async fn reviews(
    ctx: &Context<'_>,
    username: &str,
    first: Option<i32>,
    sort: Option<Sort>,
    state: Option<State>,
    scope: Reviews,
) -> Result<MergeRequestConnection> {
    let request = ctx.data::<ApiRequest>()?;
    if request.actor.is_empty() || request.actor != username {
        return Err(Error::new(DENIED));
    }
    if !matches!(state, None | Some(State::Opened))
        || !matches!(
            sort,
            None | Some(Sort::UpdatedDesc | Sort::LegacyUpdatedDesc)
        )
    {
        return Err(Error::new(
            "This list supports open merge requests ordered by last update",
        ));
    }
    let (tab, include_assigned) = match scope {
        Reviews::Authored(include_assigned) => ("assigned", include_assigned),
        Reviews::Requested(states) => {
            use MergeRequestReviewState::{ReviewStarted, Unapproved, Unreviewed};
            if states.is_some_and(|states| {
                states
                    .iter()
                    .any(|s| !matches!(s, Unapproved | Unreviewed | ReviewStarted))
            }) {
                return Err(Error::new("This list supports pending reviews"));
            }
            ("review", false)
        }
    };
    let size = first.unwrap_or(8).clamp(0, 100);
    let sections = home_reviews::sections(&request.app, username, include_assigned, size)
        .await
        .map_err(graphql_error)?;
    let Some(section) = sections.into_iter().find(|row| row.tab == tab) else {
        return Ok(MergeRequestConnection::from_nodes(Vec::new()));
    };
    let mut nodes = Vec::with_capacity(section.ids.len());
    for id in section.ids {
        if let Some(review) = mr_list::by_id(ctx, MergeRequestId(id)).await? {
            nodes.push(review);
        }
    }
    Ok(MergeRequestConnection::with_total(section.total, nodes))
}
