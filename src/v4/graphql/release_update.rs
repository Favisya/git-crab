use super::{ApiRequest, DENIED, Time, graphql_error};
use crate::v4::releases::{Changes, edit_for_graphql};
use async_graphql::{Context, Error, ID, InputObject, MaybeUndefined, Result, SimpleObject};

#[derive(InputObject)]
pub(super) struct ReleaseUpdateInput {
    project_path: ID,
    tag_name: String,
    name: MaybeUndefined<String>,
    description: MaybeUndefined<String>,
    released_at: MaybeUndefined<Time>,
    milestones: MaybeUndefined<Vec<String>>,
    client_mutation_id: Option<String>,
}

#[derive(SimpleObject)]
pub(super) struct ReleaseUpdatePayload {
    errors: Vec<String>,
    client_mutation_id: Option<String>,
}

pub(super) async fn update(
    ctx: &Context<'_>,
    input: ReleaseUpdateInput,
) -> Result<ReleaseUpdatePayload> {
    let ReleaseUpdateInput {
        project_path,
        tag_name,
        name,
        description,
        released_at,
        milestones,
        client_mutation_id,
    } = input;
    if released_at.is_null() {
        return Err(Error::new(
            "if the releasedAt argument is provided, it cannot be null",
        ));
    }
    if milestones.is_null() {
        return Err(Error::new(
            "if the milestones argument is provided, it cannot be null",
        ));
    }
    if description.is_null() {
        return Err(Error::new("A null release description is not supported"));
    }
    if !project_path.as_str().contains('/') {
        return Err(Error::new(DENIED));
    }
    if tag_name.is_empty() || tag_name.len() > 1024 || tag_name.contains('\0') {
        return Err(Error::new("Invalid release tag"));
    }
    let name = match name {
        MaybeUndefined::Null => Some(tag_name.clone()),
        other => other.take(),
    };
    let changes = Changes {
        name,
        description: description.take(),
        released_at: released_at.take().map(|time| time.0),
        milestones: milestones.take(),
        ..Changes::default()
    };
    let request = ctx.data::<ApiRequest>()?;
    let message = match edit_for_graphql(
        &request.app,
        &request.headers,
        project_path.as_str(),
        &tag_name,
        changes,
    )
    .await
    {
        Ok(()) => None,
        Err(error) => Some(
            error
                .graphql_message("Access Denied")
                .map_err(graphql_error)?,
        ),
    };
    Ok(ReleaseUpdatePayload {
        errors: message.into_iter().map(str::to_owned).collect(),
        client_mutation_id,
    })
}

#[derive(InputObject)]
pub(super) struct ReleaseDeleteInput {
    project_path: ID,
    tag_name: String,
    client_mutation_id: Option<String>,
}

pub(super) async fn delete(
    ctx: &Context<'_>,
    input: ReleaseDeleteInput,
) -> Result<ReleaseUpdatePayload> {
    let req = ctx.data::<ApiRequest>()?;
    crate::v4::releases::remove_release(
        &req.app,
        &req.headers,
        &input.project_path,
        &input.tag_name,
    )
    .await
    .map_err(graphql_error)?;
    Ok(ReleaseUpdatePayload {
        errors: vec![],
        client_mutation_id: input.client_mutation_id,
    })
}
