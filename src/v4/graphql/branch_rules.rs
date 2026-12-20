//! GraphQL backing for CE's repository settings listing and detail view.
use super::{ApiRequest, DENIED, Project, graphql_error};
use crate::{
    access::{Permission, internal},
    protection::{
        branches::{self, Access, Change},
        compile_patterns,
    },
    repository::{Repo, reference_names},
    v4::{
        open_repository,
        protected_branches::{available_keys, validate_deploy_keys},
        repository_for,
    },
};
use async_graphql::{
    Context, Error, ID, InputObject, Result, SimpleObject,
    connection::{Connection, CursorType, Edge, OpaqueCursor},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(SimpleObject)]
pub(super) struct BranchRule {
    id: ID,
    name: String,
    is_default: bool,
    matching_branches_count: i32,
    branch_protection: BranchProtection,
    squash_option: Option<BranchRuleSquash>,
}
#[derive(SimpleObject)]
struct BranchRuleSquash {
    option: String,
    help_text: String,
}
#[derive(SimpleObject)]
struct BranchProtection {
    allow_force_push: bool,
    push_access_levels: Connection<usize, BranchRole>,
    merge_access_levels: Connection<usize, BranchRole>,
}
#[derive(SimpleObject)]
struct BranchRole {
    access_level: i32,
    access_level_description: String,
    deploy_key: Option<BranchDeployKey>,
}
#[derive(SimpleObject)]
pub(super) struct BranchDeployKey {
    id: ID,
    title: String,
    user: BranchKeyOwner,
}
#[derive(SimpleObject)]
struct BranchKeyOwner {
    id: ID,
    name: String,
}

const DEPLOY_KEY: &str = "gid://gitlab/DeployKey/";

fn deploy_key(id: i64, title: String, user_id: i64, name: String) -> BranchDeployKey {
    BranchDeployKey {
        id: ID(format!("{DEPLOY_KEY}{id}")),
        title,
        user: BranchKeyOwner {
            id: ID(format!("gid://gitlab/User/{user_id}")),
            name,
        },
    }
}

pub(super) async fn available(
    ctx: &Context<'_>,
    project: &Project,
    query: Option<String>,
) -> Result<Connection<usize, BranchDeployKey>> {
    let req = ctx.data::<ApiRequest>()?;
    let (_, repo) =
        open_repository(&req.app, req.actor.clone(), project.clone()).map_err(graphql_error)?;
    let choices = available_keys(&req.app, &repo, query.as_deref().unwrap_or_default())
        .await
        .map_err(graphql_error)?;
    let mut keys = Connection::new(false, false);
    keys.edges.extend(
        choices
            .into_iter()
            .enumerate()
            .map(|(i, k)| Edge::new(i, deploy_key(k.id, k.title, k.user_id, k.name))),
    );
    Ok(keys)
}

fn roles(level: u8) -> Connection<usize, BranchRole> {
    let description = match level {
        0 => "No one",
        30 => "Developers + Maintainers",
        _ => "Maintainers",
    };
    let mut result = Connection::new(false, false);
    result.edges.push(Edge::new(
        0,
        BranchRole {
            access_level: i32::from(level),
            access_level_description: description.into(),
            deploy_key: None,
        },
    ));
    result
}

const PREFIX: &str = "gid://gitlab/BranchRule/";
async fn rules(req: &ApiRequest, project: &Project, repo: &Repo) -> Result<Vec<BranchRule>> {
    if repo.permission < Permission::Maintain {
        return Err(Error::new(DENIED));
    }
    let (rules, refs) =
        tokio::try_join!(branches::list(repo), reference_names(repo)).map_err(graphql_error)?;
    let patterns = compile_patterns(rules.keys()).map_err(|e| graphql_error(internal(e)))?;
    let mut counts = vec![0; rules.len()];
    for name in refs.iter().filter_map(|s| s.strip_prefix("refs/heads/")) {
        for idx in patterns.matches(name.as_bytes()).iter() {
            counts[idx] += 1;
        }
    }
    let ids = rules
        .values()
        .flat_map(|access| access.deploy_key_ids.iter().copied())
        .collect::<Vec<_>>();
    let mut keys = BTreeMap::new();
    if !ids.is_empty() {
        let rows: Vec<(i64, String, i64, String)> = sqlx::query_as(
            "SELECT k.api_id,k.title,a.api_id,coalesce(a.display_name,a.username)
             FROM ssh_keys k JOIN accounts a ON a.username=k.username
             JOIN project_deploy_keys g ON g.key_id=k.id
             WHERE k.deploy AND k.api_id=ANY($1) AND g.project_id=$2",
        )
        .bind(ids)
        .bind(repo.id)
        .fetch_all(&req.app.db)
        .await
        .map_err(|e| graphql_error(internal(e)))?;
        for (id, title, user_id, owner) in rows {
            keys.insert(id, (title, user_id, owner));
        }
    }
    Ok(rules
        .into_iter()
        .zip(counts)
        .map(|((name, access), count)| {
            let mut push = roles(access.push_access_level);
            if access.push_access_level == 0 && !access.deploy_key_ids.is_empty() {
                push.edges.clear();
            }
            for id in access.deploy_key_ids {
                if let Some((title, user_id, owner)) = keys.get(&id) {
                    push.edges.push(Edge::new(
                        push.edges.len(),
                        BranchRole {
                            access_level: 40,
                            access_level_description: title.clone(),
                            deploy_key: Some(deploy_key(
                                id,
                                title.clone(),
                                *user_id,
                                owner.clone(),
                            )),
                        },
                    ));
                }
            }
            BranchRule {
                id: ID(format!("{PREFIX}{}/{name}", project.api_id)),
                is_default: name == project.default_branch,
                name,
                matching_branches_count: count,
                squash_option: None,
                branch_protection: BranchProtection {
                    allow_force_push: access.allow_force_push,
                    push_access_levels: push,
                    merge_access_levels: roles(access.merge_access_level),
                },
            }
        })
        .collect())
}

pub(super) async fn protectable(ctx: &Context<'_>, project: &Project) -> Result<Vec<String>> {
    let req = ctx.data::<ApiRequest>()?;
    let (_, repo) =
        open_repository(&req.app, req.actor.clone(), project.clone()).map_err(graphql_error)?;
    if repo.permission < Permission::Maintain {
        return Err(Error::new(DENIED));
    }
    let (rules, refs) =
        tokio::try_join!(branches::list(&repo), reference_names(&repo)).map_err(graphql_error)?;
    Ok(refs
        .iter()
        .filter_map(|s| s.strip_prefix("refs/heads/"))
        .filter(|name| !rules.contains_key(*name))
        .map(str::to_owned)
        .collect())
}

pub(super) async fn list(
    ctx: &Context<'_>,
    project: &Project,
    first: Option<i32>,
    after: Option<String>,
) -> Result<Connection<OpaqueCursor<i64>, BranchRule>> {
    let req = ctx.data::<ApiRequest>()?;
    let (_, repo) =
        open_repository(&req.app, req.actor.clone(), project.clone()).map_err(graphql_error)?;
    let rows = rules(req, project, &repo).await?;
    let start = match after {
        Some(cursor) => usize::try_from(OpaqueCursor::<i64>::decode_cursor(&cursor)?.0)?,
        None => 0,
    };
    let count = usize::try_from(first.unwrap_or(256))?.min(256);
    let mut page = Connection::new(start > 0, start.saturating_add(count) < rows.len());
    page.edges.extend(
        rows.into_iter()
            .enumerate()
            .skip(start)
            .take(count)
            .map(|(i, r)| Edge::new(OpaqueCursor(i as i64 + 1), r)),
    );
    Ok(page)
}

#[derive(InputObject)]
pub(super) struct BranchRuleCreateInput {
    project_path: ID,
    name: String,
}
#[derive(InputObject)]
pub(super) struct BranchRuleDeleteInput {
    id: ID,
}
#[derive(InputObject)]
pub(super) struct BranchRuleUpdateInput {
    id: ID,
    name: Option<String>,
    branch_protection: BranchProtectionInput,
}
#[derive(InputObject)]
struct BranchProtectionInput {
    push_access_levels: Option<Vec<BranchRoleInput>>,
    merge_access_levels: Option<Vec<BranchRoleInput>>,
    allow_force_push: Option<bool>,
}
#[derive(InputObject)]
struct BranchRoleInput {
    access_level: Option<u8>,
    deploy_key_id: Option<ID>,
}
#[derive(SimpleObject)]
pub(super) struct BranchRulePayload {
    errors: Vec<String>,
    branch_rule: Option<BranchRule>,
}

fn role(items: Vec<BranchRoleInput>, keys: Option<&mut BTreeSet<i64>>) -> Result<u8> {
    let mut level = None;
    let mut keys = keys;
    for item in items {
        match (item.access_level, item.deploy_key_id) {
            (Some(value @ (0 | 30 | 40)), None) if level.is_none() => level = Some(value),
            (None, Some(id)) if keys.is_some() => {
                let id = id
                    .as_str()
                    .strip_prefix(DEPLOY_KEY)
                    .and_then(|s| s.parse::<i64>().ok())
                    .filter(|id| *id > 0)
                    .ok_or_else(|| Error::new("Invalid deploy key"))?;
                if !keys.as_deref_mut().is_some_and(|ids| ids.insert(id)) {
                    return Err(Error::new("Duplicate deploy key"));
                }
            }
            _ => return Err(Error::new("Select a single supported role")),
        }
    }
    if keys.is_some_and(|ids| !ids.is_empty()) {
        return Ok(level.unwrap_or(0));
    }
    level.ok_or_else(|| Error::new("Select a supported role"))
}

async fn apply(
    ctx: &Context<'_>,
    path: &str,
    name: String,
    change: Change,
) -> Result<BranchRulePayload> {
    let req = ctx.data::<ApiRequest>()?;
    let (project, repo) = repository_for(&req.app, req.actor.clone(), path)
        .await
        .map_err(graphql_error)?;
    let (target, tx) = match &change {
        Change::Edit { target, keys, .. } => {
            let tx = match keys {
                branches::DeployKeys::Selected(ids) => validate_deploy_keys(&req.app, &repo, ids)
                    .await
                    .map_err(graphql_error)?,
                branches::DeployKeys::Add(_) => None,
            };
            (target.clone().unwrap_or_else(|| name.clone()), tx)
        }
        _ => (name.clone(), None),
    };
    let action = branches::change(&repo, name, change)
        .await
        .map_err(graphql_error)?;
    if let Some(tx) = tx {
        tx.commit().await.map_err(|e| graphql_error(internal(e)))?;
    }
    let branch_rule = if action.is_some() {
        rules(req, &project, &repo)
            .await?
            .into_iter()
            .find(|r| r.name == target)
    } else {
        None
    };
    Ok(BranchRulePayload {
        errors: vec![],
        branch_rule,
    })
}

fn split_id(id: &ID) -> Result<(&str, &str)> {
    id.as_str()
        .strip_prefix(PREFIX)
        .and_then(|s| s.split_once('/'))
        .ok_or_else(|| Error::new(DENIED))
}

pub(super) async fn create(
    ctx: &Context<'_>,
    input: BranchRuleCreateInput,
) -> Result<BranchRulePayload> {
    apply(
        ctx,
        input.project_path.as_str(),
        input.name,
        Change::Create(Access {
            push_access_level: 40,
            ..Access::legacy()
        }),
    )
    .await
}
pub(super) async fn delete(
    ctx: &Context<'_>,
    input: BranchRuleDeleteInput,
) -> Result<BranchRulePayload> {
    let (path, name) = split_id(&input.id)?;
    apply(
        ctx,
        path,
        name.to_string(),
        Change::Remove {
            require_existing: true,
        },
    )
    .await
}
pub(super) async fn update(
    ctx: &Context<'_>,
    input: BranchRuleUpdateInput,
) -> Result<BranchRulePayload> {
    let (path, name) = split_id(&input.id)?;
    let access = input.branch_protection;
    let mut keys = BTreeSet::new();
    let edit = Change::Edit {
        push: access
            .push_access_levels
            .map(|items| role(items, Some(&mut keys)))
            .transpose()?,
        merge: access
            .merge_access_levels
            .map(|items| role(items, None))
            .transpose()?,
        force: access.allow_force_push,
        keys: if keys.is_empty() {
            branches::DeployKeys::Add(keys)
        } else {
            branches::DeployKeys::Selected(keys)
        },
        target: input.name.filter(|new| new != name),
    };
    apply(ctx, path, name.to_string(), edit).await
}
