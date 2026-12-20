use super::{ApiRequest, Package, graphql_error, internal};
use async_graphql::{
    Context, ID, Result, SimpleObject, Union,
    connection::{Connection, Edge},
};
use serde_json::Value;

#[derive(Union)]
pub(super) enum PackageMetadata {
    Conan(ConanMetadata),
    Maven(MavenMetadata),
    Nuget(NugetMetadata),
    Pypi(PypiMetadata),
    Composer(ComposerMetadata),
}
#[derive(SimpleObject)]
pub(super) struct ConanMetadata {
    id: ID,
    package_channel: String,
    package_username: String,
    recipe: String,
    recipe_path: String,
}
#[derive(SimpleObject)]
pub(super) struct MavenMetadata {
    id: ID,
    app_name: String,
    app_group: String,
    app_version: String,
    path: String,
}
#[derive(SimpleObject)]
pub(super) struct NugetMetadata {
    id: ID,
    icon_url: Option<String>,
    license_url: Option<String>,
    project_url: Option<String>,
}
#[derive(SimpleObject)]
pub(super) struct PypiMetadata {
    id: ID,
    author_email: Option<String>,
    keywords: Option<String>,
    required_python: Option<String>,
    summary: Option<String>,
}
#[derive(SimpleObject)]
pub(super) struct ComposerMetadata {
    target_sha: Option<String>,
    composer_json: ComposerManifest,
}
#[derive(SimpleObject)]
struct ComposerManifest {
    license: Option<String>,
    version: Option<String>,
}
#[derive(SimpleObject)]
pub(super) struct PackageDependencyLink {
    id: ID,
    dependency: PackageDependency,
    dependency_type: String,
    metadata: NugetDependencyLinkMetadata,
}
#[derive(SimpleObject)]
struct PackageDependency {
    id: ID,
    name: String,
    version_pattern: Option<String>,
}
#[derive(SimpleObject)]
struct NugetDependencyLinkMetadata {
    id: ID,
    target_framework: Option<String>,
}

async fn data(ctx: &Context<'_>, package: &Package) -> Result<Value> {
    let req = ctx.data::<ApiRequest>()?;
    let sql = if package.package_type == "composer" {
        "SELECT coalesce(composer_metadata,'{}'::jsonb) FROM generic_packages WHERE id=$1"
    } else {
        "SELECT metadata FROM generic_package_files WHERE package_id=$1 AND pending_delete_at IS NULL AND metadata IS NOT NULL ORDER BY id LIMIT 1"
    };
    Ok(sqlx::query_scalar::<_, Value>(sql)
        .bind(package.id)
        .fetch_optional(&req.app.db)
        .await
        .map_err(|e| graphql_error(internal(e)))?
        .unwrap_or_default())
}
fn text(data: &Value, key: &str) -> Option<String> {
    data[key].as_str().map(str::to_owned)
}

pub(super) async fn load(ctx: &Context<'_>, package: &Package) -> Result<Option<PackageMetadata>> {
    let id = ID(format!("gid://gitlab/Packages::Metadata/{}", package.id));
    Ok(Some(match package.package_type.as_str() {
        "conan" => {
            let Some((_, tail)) = package.name.split_once('@') else {
                return Ok(None);
            };
            let Some((user, channel)) = tail.split_once('/') else {
                return Ok(None);
            };
            PackageMetadata::Conan(ConanMetadata {
                id,
                package_channel: channel.into(),
                package_username: user.into(),
                recipe: package.name.clone(),
                recipe_path: package.name.replace('@', "/"),
            })
        }
        "maven" => {
            let Some((group, name)) = package.name.rsplit_once('/') else {
                return Ok(None);
            };
            PackageMetadata::Maven(MavenMetadata {
                id,
                app_name: name.into(),
                app_group: group.replace('/', "."),
                app_version: package.version.clone(),
                path: package.name.clone(),
            })
        }
        "nuget" => {
            let metadata = data(ctx, package).await?;
            let fields = &metadata["fields"];
            PackageMetadata::Nuget(NugetMetadata {
                id,
                icon_url: text(fields, "iconUrl"),
                license_url: text(fields, "licenseUrl"),
                project_url: text(fields, "projectUrl"),
            })
        }
        "pypi" => {
            let value = data(ctx, package).await?;
            PackageMetadata::Pypi(PypiMetadata {
                id,
                author_email: text(&value, "author_email"),
                keywords: text(&value, "keywords"),
                required_python: text(&value, "requires_python"),
                summary: text(&value, "summary"),
            })
        }
        "composer" => {
            let value = data(ctx, package).await?;
            let manifest = &value["manifest"];
            PackageMetadata::Composer(ComposerMetadata {
                target_sha: text(&value, "sha"),
                composer_json: ComposerManifest {
                    license: text(manifest, "license"),
                    version: text(manifest, "version"),
                },
            })
        }
        _ => return Ok(None),
    }))
}

pub(super) async fn dependencies(
    ctx: &Context<'_>,
    package: &Package,
) -> Result<Connection<usize, PackageDependencyLink>> {
    let mut links = Connection::new(false, false);
    if package.package_type == "nuget" {
        let value = data(ctx, package).await?;
        for group in value["groups"].as_array().into_iter().flatten() {
            for dep in group["dependencies"].as_array().into_iter().flatten() {
                let Some(name) = text(dep, "id") else {
                    continue;
                };
                let index = links.edges.len();
                let id = ID(format!(
                    "gid://gitlab/Packages::DependencyLink/{}/{index}",
                    package.id
                ));
                links.edges.push(Edge::new(
                    index,
                    PackageDependencyLink {
                        id: id.clone(),
                        dependency_type: "DEPENDENCIES".into(),
                        dependency: PackageDependency {
                            id: id.clone(),
                            name,
                            version_pattern: text(dep, "range"),
                        },
                        metadata: NugetDependencyLinkMetadata {
                            id,
                            target_framework: text(group, "targetFramework"),
                        },
                    },
                ));
            }
        }
    }
    Ok(links)
}
