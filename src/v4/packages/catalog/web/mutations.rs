use super::super::{mark_deleted, package};
use super::{ApiRequest, PackageId, auth, details, graphql_error};
use crate::{
    access::{Permission, internal},
    v4::packages::protection,
};
use async_graphql::{Context, Error, ID, InputObject, Result, SimpleObject};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(transparent)]
struct FileId(String);
async_graphql::scalar!(FileId, "PackagesPackageFileID");
#[derive(InputObject)]
#[graphql(name = "DestroyPackageFilesInput")]
pub(in crate::v4) struct DeleteFiles {
    project_path: ID,
    ids: Vec<FileId>,
}
#[derive(InputObject)]
#[graphql(name = "DestroyPackagesInput")]
pub(in crate::v4) struct DeletePackages {
    ids: Vec<PackageId>,
}
#[derive(SimpleObject)]
pub(in crate::v4) struct Deleted {
    errors: Vec<String>,
}

pub(in crate::v4) async fn delete_packages(
    ctx: &Context<'_>,
    input: DeletePackages,
) -> Result<Deleted> {
    let req = ctx.data::<ApiRequest>()?;
    if !(1..=100).contains(&input.ids.len()) {
        return Err(Error::new("Select 1–100 packages"));
    }
    let mut ids = input
        .ids
        .iter()
        .map(PackageId::number)
        .collect::<Result<Vec<_>>>()?;
    ids.sort_unstable();
    ids.dedup();
    let mut access = details::lookup(req, ids[0], Permission::Maintain)
        .await
        .map_err(graphql_error)?;
    for id in ids {
        let row = package(&mut access, id, true)
            .await
            .map_err(graphql_error)?;
        protection::check_delete(&req.app, &mut access, &row.package_type, &row.name)
            .await
            .map_err(graphql_error)?;
        mark_deleted(&mut access, id).await.map_err(graphql_error)?;
    }
    access
        .tx
        .commit()
        .await
        .map_err(|e| graphql_error(internal(e)))?;
    Ok(Deleted { errors: vec![] })
}

pub(in crate::v4) async fn delete_files(ctx: &Context<'_>, input: DeleteFiles) -> Result<Deleted> {
    let req = ctx.data::<ApiRequest>()?;
    if !(1..=100).contains(&input.ids.len()) {
        return Err(Error::new("Select 1–100 files"));
    }
    let mut access = auth::grant(
        &req.app,
        &req.headers,
        input.project_path.as_str(),
        Permission::Maintain,
    )
    .await
    .map_err(graphql_error)?;
    let ids = input
        .ids
        .iter()
        .map(|id| {
            id.0.strip_prefix(details::FILE)
                .and_then(|n| n.parse::<i64>().ok())
                .filter(|id| *id > 0)
                .ok_or_else(|| Error::new("Invalid file ID"))
        })
        .collect::<Result<Vec<_>>>()?;
    let files:Vec<(i64,i64)>=sqlx::query_as(
        "SELECT f.package_id,f.id FROM generic_package_files f JOIN generic_packages p ON p.id=f.package_id
         WHERE f.id=ANY($1) AND p.project_id=$2 AND f.pending_delete_at IS NULL ORDER BY f.package_id,f.id")
        .bind(&ids).bind(access.project.id).fetch_all(&mut *access.tx).await.map_err(|e|graphql_error(internal(e)))?;
    if files.len() != ids.len() {
        return Err(Error::new("File not found"));
    }
    for (id, file) in files {
        super::super::remove_file(&req.app, &mut access, id, file)
            .await
            .map_err(graphql_error)?;
    }
    access
        .tx
        .commit()
        .await
        .map_err(|e| graphql_error(internal(e)))?;
    Ok(Deleted { errors: vec![] })
}
