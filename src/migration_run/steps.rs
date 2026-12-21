//! The order in which the existing importers run.

use super::source::{Project, Source};
use crate::migration_plan::{NamespaceType, Support};
use anyhow::{Context, Result};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    Accounts,
    Groups,
    Repository,
    ProjectMembers,
    Labels,
    Milestones,
    Issues,
    Releases,
    Fork,
    MergeRequests,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Self::Accounts => "accounts",
            Self::Groups => "groups",
            Self::Repository => "repository",
            Self::ProjectMembers => "project_members",
            Self::Labels => "labels",
            Self::Milestones => "milestones",
            Self::Issues => "issues",
            Self::Releases => "releases",
            Self::Fork => "fork",
            Self::MergeRequests => "merge_requests",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", content = "source_id", rename_all = "snake_case")]
pub(super) enum Subject {
    Instance,
    Group(i64),
    Project(i64),
}

impl Subject {
    /// Key of the checkpoint row.
    pub fn key(self) -> String {
        match self {
            Self::Instance => "instance".to_owned(),
            Self::Group(id) => format!("group:{id}"),
            Self::Project(id) => format!("project:{id}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Step {
    pub subject: Subject,
    pub stage: Stage,
}

pub(super) fn tree(project: i64) -> String {
    format!("projects/{project}/tree")
}

pub(super) fn relation(project: i64, stage: Stage) -> String {
    format!("{}/{}.ndjson", tree(project), stage.name())
}

/// Accounts and groups come first, then every repository, so that source IDs are reserved before
/// anything refers to them. Fork links precede merge requests, which need the fork network.
pub(super) fn order(source: &Source) -> Vec<Step> {
    let mut steps = vec![Step {
        subject: Subject::Instance,
        stage: Stage::Accounts,
    }];
    let roots = source
        .namespaces
        .values()
        .filter(|row| row.kind == NamespaceType::Group && row.parent_id.is_none());
    steps.extend(roots.map(|row| Step {
        subject: Subject::Group(row.id),
        stage: Stage::Groups,
    }));
    let mut each = |stage: Stage, wanted: &dyn Fn(&Project) -> bool| {
        steps.extend(
            source
                .projects
                .values()
                .filter(|project| wanted(project))
                .map(|project| Step {
                    subject: Subject::Project(project.source_project),
                    stage,
                }),
        );
    };
    let exported =
        |stage| move |project: &Project| source.has(&relation(project.source_project, stage));
    each(Stage::Repository, &|_| true);
    for stage in [
        Stage::ProjectMembers,
        Stage::Labels,
        Stage::Milestones,
        Stage::Issues,
        Stage::Releases,
    ] {
        each(stage, &exported(stage));
    }
    each(Stage::Fork, &|project| {
        project
            .forked_from
            .is_some_and(|parent| source.projects.contains_key(&parent))
    });
    each(Stage::MergeRequests, &exported(Stage::MergeRequests));
    steps
}

/// Work on one project that this command leaves to the operator.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct Remaining {
    pub record_type: String,
    pub action: String,
}

/// Types that the stages above import and the final audit checks.
const COVERED: [&str; 13] = [
    "issue_links",
    "issue_notes",
    "issue_state_events",
    "issues",
    "labels",
    "merge_request_approvals",
    "merge_request_links",
    "merge_request_notes",
    "merge_requests",
    "milestones",
    "project_members",
    "release_links",
    "releases",
];

pub(super) fn remaining(project: &Project) -> Vec<Remaining> {
    project
        .support
        .iter()
        .filter(|(name, support)| **support != Support::Absent && !COVERED.contains(&name.as_str()))
        .map(|(name, support)| Remaining {
            record_type: name.clone(),
            action: match support {
                Support::Supported => "run the matching importer and check its report".to_owned(),
                _ => "follow the action that plan-migration reported".to_owned(),
            },
        })
        .collect()
}

/// The local account that owns the project's namespace.
pub(super) fn owner<'a>(
    source: &Source,
    project: &'a Project,
    group_owner: Option<&'a str>,
) -> Result<&'a str> {
    if source.is_personal(project) {
        Ok(project.route()?.0)
    } else {
        group_owner.context("the manifest contains groups; name their owner with --group-owner")
    }
}
