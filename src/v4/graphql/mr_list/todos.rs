pub(in crate::v4::graphql) use crate::v4::graphql::todo_dashboard::TodoConnection;
use crate::v4::graphql::{Time, todo_dashboard::Todo};
use crate::{
    access::internal,
    v4::{
        graphql::{ApiRequest, DENIED, graphql_error},
        metadata::Kind,
        personal,
    },
};
use async_graphql::{
    Context, Enum, Error, ID, InputObject, InputValueError, InputValueResult, Result, Scalar,
    ScalarType, SimpleObject, Value,
};

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
#[graphql(name = "TodoStateEnum")]
pub(in crate::v4::graphql) enum TodoState {
    #[graphql(name = "pending")]
    Pending,
    #[graphql(name = "done")]
    Done,
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct TodoCreateInput {
    target_id: ID,
    client_mutation_id: Option<String>,
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct TodoMarkDoneInput {
    id: TodoId,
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
    let todo = personal::complete_todo(&req.app, &req.headers, input.id.0)
        .await
        .map_err(graphql_error)?;
    Ok(TodoPayload {
        todo: Some(Todo::new(todo.id, true)),
        errors: vec![],
        client_mutation_id: input.client_mutation_id,
    })
}

struct TodoId(i64);

#[Scalar(name = "TodoID")]
impl ScalarType for TodoId {
    fn parse(value: Value) -> InputValueResult<Self> {
        let Value::String(value) = value else {
            return Err(InputValueError::expected_type(value));
        };
        value
            .strip_prefix("gid://gitlab/Todo/")
            .and_then(|id| id.parse().ok())
            .filter(|n| *n > 0)
            .map(Self)
            .ok_or_else(|| InputValueError::custom("Invalid to-do global ID"))
    }
    fn to_value(&self) -> Value {
        Value::String(format!("gid://gitlab/Todo/{}", self.0))
    }
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct TodoSnoozeInput {
    id: TodoId,
    snooze_until: Time,
    client_mutation_id: Option<String>,
}

#[derive(InputObject)]
pub(in crate::v4::graphql) struct TodosInput {
    ids: Vec<TodoId>,
    snooze_until: Option<Time>,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(in crate::v4::graphql) struct TodosPayload {
    todos: Vec<Todo>,
    errors: Vec<String>,
    client_mutation_id: Option<String>,
}

#[derive(PartialEq, Eq)]
pub(in crate::v4::graphql) enum Change {
    Resolve,
    Restore,
    Snooze,
    Unsnooze,
}

pub(in crate::v4::graphql) async fn change_many(
    ctx: &Context<'_>,
    input: TodosInput,
    change: Change,
) -> Result<TodosPayload> {
    let req = ctx.data::<ApiRequest>()?;
    if req.actor.is_empty() {
        return Err(Error::new(DENIED));
    }
    if input.ids.len() > 100 {
        return Err(Error::new("Too many to-do items requested."));
    }
    let ids = input.ids.into_iter().map(|id| id.0).collect::<Vec<_>>();
    let until = if change == Change::Snooze {
        Some(
            input
                .snooze_until
                .map(|time| time.0)
                .filter(|time| *time > chrono::Utc::now())
                .ok_or_else(|| Error::new("Choose a future time"))?,
        )
    } else {
        None
    };
    // Keep ownership, visibility and the state transition in the same statement.
    let result = sqlx::query_as::<_, (i64, bool)>(
        "UPDATE personal_todos t SET done_at=CASE WHEN $3 THEN now() END, snoozed_until=$4
         WHERE t.username=$1 AND t.id=ANY($2) AND (t.done_at IS NOT NULL)=$5
         AND forge_thread_visible($1,t.project_id,t.issue_iid,t.review_iid,t.issue_note_id)
         RETURNING t.id,t.done_at IS NOT NULL",
    )
    .bind(&req.actor)
    .bind(ids)
    .bind(change == Change::Resolve)
    .bind(until)
    .bind(change == Change::Restore)
    .fetch_all(&req.app.db)
    .await;
    let (todos, errors) = match result {
        Ok(rows) => (
            rows.into_iter()
                .map(|(id, done)| Todo::new(id, done))
                .collect(),
            vec![],
        ),
        Err(sqlx::Error::Database(err)) if err.is_unique_violation() => (
            vec![],
            vec!["A pending to-do item already exists for this target.".to_owned()],
        ),
        Err(err) => return Err(graphql_error(internal(err))),
    };
    Ok(TodosPayload {
        todos,
        errors,
        client_mutation_id: input.client_mutation_id,
    })
}

pub(in crate::v4::graphql) async fn change_one(
    ctx: &Context<'_>,
    input: TodoMarkDoneInput,
    change: Change,
) -> Result<TodoPayload> {
    single(ctx, input, None, change).await
}

pub(in crate::v4::graphql) async fn snooze(
    ctx: &Context<'_>,
    input: TodoSnoozeInput,
) -> Result<TodoPayload> {
    single(
        ctx,
        TodoMarkDoneInput {
            id: input.id,
            client_mutation_id: input.client_mutation_id,
        },
        Some(input.snooze_until),
        Change::Snooze,
    )
    .await
}

async fn single(
    ctx: &Context<'_>,
    input: TodoMarkDoneInput,
    until: Option<Time>,
    change: Change,
) -> Result<TodoPayload> {
    let mut payload = change_many(
        ctx,
        TodosInput {
            ids: vec![input.id],
            snooze_until: until,
            client_mutation_id: input.client_mutation_id,
        },
        change,
    )
    .await?;
    if payload.todos.is_empty() && payload.errors.is_empty() {
        return Err(Error::new(DENIED));
    }
    Ok(TodoPayload {
        todo: payload.todos.pop(),
        errors: payload.errors,
        client_mutation_id: payload.client_mutation_id,
    })
}
