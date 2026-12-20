//! The CE Pages pipeline wizard writes one CI configuration through the
//! regular repository commit path, including branch permissions and hooks.
use super::{authorize, internal};
use crate::v4::{
    files::edit,
    graphql::{ApiRequest, graphql_error},
    project_settings,
};
use async_graphql::{Context, Enum, Error, ID, InputObject, Result, SimpleObject};
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Eq, Enum)]
enum CommitActionMode {
    Create,
    Update,
}

#[derive(InputObject)]
struct CommitAction {
    action: CommitActionMode,
    file_path: String,
    content: String,
}

#[derive(InputObject)]
pub(in crate::v4) struct CommitCreateInput {
    project_path: ID,
    branch: String,
    message: String,
    actions: Vec<CommitAction>,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
struct PagesCommit {
    id: ID,
}

#[derive(SimpleObject)]
pub(in crate::v4) struct CommitCreatePayload {
    commit: PagesCommit,
    content: String,
    errors: Vec<String>,
    client_mutation_id: Option<String>,
}

pub(in crate::v4) async fn commit(
    ctx: &Context<'_>,
    input: CommitCreateInput,
) -> Result<CommitCreatePayload> {
    let request = ctx.data::<ApiRequest>()?;
    let [file] = input.actions.as_slice() else {
        return Err(Error::new("Expected one Pages pipeline configuration"));
    };
    let filename = file.file_path.strip_prefix('/').unwrap_or(&file.file_path);
    if filename != ".gitlab-ci.yml" {
        return Err(Error::new("Expected the Pages pipeline configuration file"));
    }
    let auth = authorize(&request.app, &request.headers, input.project_path.as_str())
        .await
        .map_err(graphql_error)?;
    auth.tx
        .commit()
        .await
        .map_err(|e| graphql_error(internal(e)))?;
    let _guard = project_settings::writable(&request.app, &auth.project)
        .await
        .map_err(graphql_error)?;
    let operation = match file.action {
        CommitActionMode::Create => "create",
        CommitActionMode::Update => "update",
    };
    let batch = serde_json::from_value(json!({
        "branch": input.branch,
        "commit_message": input.message,
        "actions": [{
            "action": operation,
            "file_path": filename,
            "content": file.content,
        }]
    }))
    .map_err(|e| graphql_error(internal(e)))?;
    let (_, sha) = edit::publish_batch(
        &request.app,
        &request.headers,
        &auth.project.api_id.to_string(),
        batch,
    )
    .await
    .map_err(graphql_error)?;
    Ok(CommitCreatePayload {
        commit: PagesCommit { id: ID(sha) },
        content: file.content.clone(),
        errors: vec![],
        client_mutation_id: input.client_mutation_id,
    })
}

#[derive(InputObject)]
pub(in crate::v4) struct PagesMarkOnboardingCompleteInput {
    project_path: ID,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(in crate::v4) struct PagesMarkOnboardingCompletePayload {
    onboarding_complete: bool,
    errors: Vec<String>,
    client_mutation_id: Option<String>,
}

pub(in crate::v4) async fn onboarding(
    ctx: &Context<'_>,
    input: PagesMarkOnboardingCompleteInput,
) -> Result<PagesMarkOnboardingCompletePayload> {
    let request = ctx.data::<ApiRequest>()?;
    let mut auth = authorize(&request.app, &request.headers, input.project_path.as_str())
        .await
        .map_err(graphql_error)?;
    // The local Pages workflow derives onboarding state from Pages jobs.
    // The wizard cannot mark an unconfigured project as deployed.
    let complete: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM ci_jobs j JOIN ci_pipelines p ON p.id=j.pipeline_id
            WHERE p.project_id=$1 AND j.pages_publish IS NOT NULL)",
    )
    .bind(auth.project.id)
    .fetch_one(&mut *auth.tx)
    .await
    .map_err(|e| graphql_error(internal(e)))?;
    auth.tx
        .commit()
        .await
        .map_err(|e| graphql_error(internal(e)))?;
    Ok(PagesMarkOnboardingCompletePayload {
        onboarding_complete: complete,
        errors: vec![],
        client_mutation_id: input.client_mutation_id,
    })
}
