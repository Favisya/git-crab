use super::{Access, LookupScope, SnippetId, SnippetNode, VisibilityLevelsEnum, lookup};
use crate::{
    access::WebError,
    v4::{
        bad_request,
        graphql::{ApiRequest, graphql_error},
        snippets::{
            Create, Edit, create_in, edit_in,
            files::{Action, FileChange, InitialFile},
            remove_in,
        },
    },
};
use async_graphql::{Context, ID, InputObject, Result, SimpleObject};
use axum::http::StatusCode;

impl VisibilityLevelsEnum {
    pub(in crate::v4) fn value(self) -> String {
        match self {
            Self::Public => "public",
            Self::Internal => "internal",
            Self::Private => "private",
        }
        .into()
    }
}

#[derive(InputObject)]
struct SnippetBlobActionInputType {
    action: Action,
    file_path: String,
    previous_path: Option<String>,
    content: Option<String>,
}

#[derive(InputObject)]
pub(in crate::v4) struct CreateSnippetInput {
    title: String,
    description: Option<String>,
    visibility_level: VisibilityLevelsEnum,
    project_path: Option<ID>,
    uploaded_files: Option<Vec<String>>,
    blob_actions: Option<Vec<SnippetBlobActionInputType>>,
    client_mutation_id: Option<String>,
}

#[derive(InputObject)]
pub(in crate::v4) struct UpdateSnippetInput {
    id: SnippetId,
    title: Option<String>,
    description: Option<String>,
    visibility_level: Option<VisibilityLevelsEnum>,
    blob_actions: Option<Vec<SnippetBlobActionInputType>>,
    client_mutation_id: Option<String>,
}

#[derive(InputObject)]
pub(in crate::v4) struct DestroySnippetInput {
    id: SnippetId,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(in crate::v4) struct CreateSnippetPayload {
    errors: Vec<String>,
    snippet: Option<SnippetNode>,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(in crate::v4) struct UpdateSnippetPayload {
    errors: Vec<String>,
    snippet: Option<SnippetNode>,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(in crate::v4) struct DestroySnippetPayload {
    errors: Vec<String>,
    client_mutation_id: Option<String>,
}

fn mutation_errors(error: WebError) -> Result<Vec<String>> {
    match error.0 {
        StatusCode::NOT_FOUND | StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => {
            Err(graphql_error(error))
        }
        status if status.is_client_error() => Ok(vec![error.1.to_owned()]),
        _ => Err(graphql_error(error)),
    }
}

async fn node(request: &ApiRequest, id: SnippetId) -> Result<SnippetNode> {
    let scope = if id.project {
        LookupScope::GlobalApi
    } else {
        LookupScope::Personal
    };
    let (project, snippet) = lookup(&request.app, &request.actor, id.number, scope, Access::Read)
        .await
        .map_err(graphql_error)?;
    if project.is_some() != id.project {
        return Err(graphql_error(crate::access::missing()));
    }
    Ok(SnippetNode {
        id,
        snippet,
        project,
    })
}

pub(in crate::v4) async fn create(
    ctx: &Context<'_>,
    input: CreateSnippetInput,
) -> Result<CreateSnippetPayload> {
    let request = ctx.data::<ApiRequest>()?;
    if input.uploaded_files.is_some_and(|files| !files.is_empty()) {
        return Ok(CreateSnippetPayload {
            snippet: None,
            errors: vec!["Upload description attachments separately and add their links.".into()],
            client_mutation_id: input.client_mutation_id,
        });
    }
    let files = input
        .blob_actions
        .unwrap_or_default()
        .into_iter()
        .map(|action| {
            // CE snippets/utils/blob.js repeats filePath as previousPath on creation.
            if action.action != Action::Create
                || action
                    .previous_path
                    .as_ref()
                    .is_some_and(|path| path != &action.file_path)
            {
                return Err(bad_request("New snippets require create actions"));
            }
            let content = action
                .content
                .ok_or_else(|| bad_request("Missing file content"))?;
            Ok(InitialFile {
                file_path: action.file_path,
                content,
            })
        })
        .collect::<Result<Vec<_>, _>>();
    let route = input
        .project_path
        .as_ref()
        .map(|id| id.0.as_str())
        .filter(|path| !path.is_empty());
    let result = match files {
        Ok(files) => {
            create_in(
                &request.app,
                &request.headers,
                route,
                Create {
                    title: input.title,
                    description: input.description,
                    visibility: Some(input.visibility_level.value()),
                    files: Some(files),
                    file_name: None,
                    content: None,
                },
            )
            .await
        }
        Err(error) => Err(error),
    };
    let (snippet, errors) = match result {
        Ok((_, data)) => {
            let number = data["id"]
                .as_i64()
                .ok_or_else(|| async_graphql::Error::new("Missing snippet ID"))?;
            (
                Some(
                    node(
                        request,
                        SnippetId {
                            number,
                            project: route.is_some(),
                        },
                    )
                    .await?,
                ),
                vec![],
            )
        }
        Err(error) => (None, mutation_errors(error)?),
    };
    Ok(CreateSnippetPayload {
        snippet,
        errors,
        client_mutation_id: input.client_mutation_id,
    })
}

pub(in crate::v4) async fn update(
    ctx: &Context<'_>,
    input: UpdateSnippetInput,
) -> Result<UpdateSnippetPayload> {
    let request = ctx.data::<ApiRequest>()?;
    let before = node(request, input.id).await?;
    let result = edit_in(
        &request.app,
        &request.headers,
        input.id.number,
        LookupScope::for_route(before.project_path(), false),
        Edit {
            title: input.title,
            description: input.description,
            visibility: input.visibility_level.map(VisibilityLevelsEnum::value),
            files: input.blob_actions.map(|actions| {
                actions
                    .into_iter()
                    .map(|action| FileChange {
                        action: action.action,
                        file_path: Some(action.file_path),
                        previous_path: action.previous_path,
                        content: action.content,
                    })
                    .collect()
            }),
            ..Edit::default()
        },
    )
    .await;
    let (snippet, errors) = match result {
        Ok(_) => (node(request, input.id).await?, vec![]),
        Err(error) => (before, mutation_errors(error)?),
    };
    Ok(UpdateSnippetPayload {
        snippet: Some(snippet),
        errors,
        client_mutation_id: input.client_mutation_id,
    })
}

pub(in crate::v4) async fn destroy(
    ctx: &Context<'_>,
    input: DestroySnippetInput,
) -> Result<DestroySnippetPayload> {
    let request = ctx.data::<ApiRequest>()?;
    let snippet = node(request, input.id).await?;
    let result = remove_in(
        &request.app,
        &request.headers,
        input.id.number,
        LookupScope::for_route(snippet.project_path(), false),
    )
    .await;
    Ok(DestroySnippetPayload {
        errors: match result {
            Ok(_) => vec![],
            Err(error) => mutation_errors(error)?,
        },
        client_mutation_id: input.client_mutation_id,
    })
}
