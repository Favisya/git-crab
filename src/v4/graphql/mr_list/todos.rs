use async_graphql::{Enum, ID, SimpleObject};

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
#[graphql(name = "TodoStateEnum")]
pub(in crate::v4::graphql) enum TodoState {
    #[graphql(name = "pending")]
    Pending,
    #[graphql(name = "done")]
    Done,
}

#[derive(SimpleObject)]
struct Todo {
    id: ID,
    state: TodoState,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct TodoConnection {
    nodes: Vec<Todo>,
}

impl Todo {
    fn new(id: i64, done: bool) -> Self {
        Self {
            id: ID(format!("gid://gitlab/Todo/{id}")),
            state: if done {
                TodoState::Done
            } else {
                TodoState::Pending
            },
        }
    }
}

impl TodoConnection {
    pub(in crate::v4::graphql) fn new(rows: Vec<(i64, bool)>) -> Self {
        Self {
            nodes: rows
                .into_iter()
                .map(|(id, done)| Todo::new(id, done))
                .collect(),
        }
    }
}

use crate::{
    access::internal,
    v4::{
        graphql::{ApiRequest, DENIED, graphql_error},
        metadata::Kind,
        personal,
    },
};
use async_graphql::{Context, Error, InputObject, Result};

#[derive(InputObject)]
pub(in crate::v4::graphql) struct TodoCreateInput {
    target_id: ID,
    client_mutation_id: Option<String>,
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct TodoMarkDoneInput {
    id: ID,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct TodoPayload {
    todo: Option<Todo>,
    errors: Vec<String>,
    client_mutation_id: Option<String>,
}

fn parse_id(gid: &ID) -> Result<(&str, i64)> {
    let (model, key) = gid
        .strip_prefix("gid://gitlab/")
        .and_then(|path| path.split_once('/'))
        .ok_or_else(|| Error::new(DENIED))?;
    let id = key
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| Error::new(DENIED))?;
    Ok((model, id))
}

pub(in crate::v4::graphql) async fn create(
    ctx: &Context<'_>,
    input: TodoCreateInput,
) -> Result<TodoPayload> {
    let req = ctx.data::<ApiRequest>()?;
    let (model, id) = parse_id(&input.target_id)?;
    let kind = match model {
        "Issue" | "WorkItem" => Kind::Issue,
        "MergeRequest" => Kind::Review,
        _ => return Err(Error::new(DENIED)),
    };
    let (project, iid): (i64, i64) = sqlx::query_as(
        "SELECT p.api_id, i.iid FROM personal_targets i
         JOIN forge_visible_projects($1) p ON p.id=i.project_id
         WHERE i.kind=$2 AND i.target_id=$3",
    )
    .bind(&req.actor)
    .bind(kind.name())
    .bind(id)
    .fetch_optional(&req.app.db)
    .await
    .map_err(internal)
    .map_err(graphql_error)?
    .ok_or_else(|| Error::new(DENIED))?;
    let todo = personal::create_todo(&req.app, &req.headers, &project.to_string(), iid, kind)
        .await
        .map_err(graphql_error)?;
    Ok(TodoPayload {
        todo: todo.map(|t| Todo::new(t.id, false)),
        errors: vec![],
        client_mutation_id: input.client_mutation_id,
    })
}

pub(in crate::v4::graphql) async fn mark_done(
    ctx: &Context<'_>,
    input: TodoMarkDoneInput,
) -> Result<TodoPayload> {
    let req = ctx.data::<ApiRequest>()?;
    let ("Todo", id) = parse_id(&input.id)? else {
        return Err(Error::new(DENIED));
    };
    let todo = personal::complete_todo(&req.app, &req.headers, id)
        .await
        .map_err(graphql_error)?;
    Ok(TodoPayload {
        todo: Some(Todo::new(todo.id, true)),
        errors: vec![],
        client_mutation_id: input.client_mutation_id,
    })
}
