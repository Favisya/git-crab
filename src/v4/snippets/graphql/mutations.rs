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

impl SnippetBlobActionInputType {
    fn initial_file(self) -> Result<InitialFile, WebError> {
        // The CE editor repeats the new file name in previousPath on create.
        if self.action != Action::Create
            || self
                .previous_path
                .as_deref()
                .is_some_and(|previous| previous != self.file_path)
        {
            return Err(bad_request("New snippets require create actions"));
        }
        Ok(InitialFile {
            file_path: self.file_path,
            content: self
                .content
                .ok_or_else(|| bad_request("Missing file content"))?,
        })
    }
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
        .map(SnippetBlobActionInputType::initial_file)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ce_editor_can_repeat_the_new_path_but_cannot_move_a_file_on_create() {
        let initial = |action, previous: Option<&str>| {
            SnippetBlobActionInputType {
                action,
                file_path: "first.txt".into(),
                previous_path: previous.map(str::to_owned),
                content: Some("first".into()),
            }
            .initial_file()
        };
        for previous in [None, Some("first.txt")] {
            let file = initial(Action::Create, previous).unwrap_or_else(|e| panic!("{}", e.1));
            assert_eq!(file.file_path, "first.txt");
            assert_eq!(file.content, "first");
        }
        assert!(initial(Action::Create, Some("other.txt")).is_err());
        assert!(initial(Action::Move, Some("first.txt")).is_err());
    }
}
