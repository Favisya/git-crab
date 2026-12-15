use super::{
    App, Grant, HeaderMap, Json, Path, Response, State, StatusCode, Value, Version, WebError,
    WebResult, base, find, internal, json, missing, package_missing, read,
};
use axum::{extract::Query, response::IntoResponse};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;

#[derive(sqlx::FromRow)]
struct Release {
    name: String,
    version: String,
    created_at: DateTime<Utc>,
    path: String,
    metadata: Value,
}

impl Release {
    fn url(&self, root: &str) -> String {
        format!("{root}/metadata/{}/{}.json", self.name, self.version)
    }
    fn version_key(&self) -> Option<Version> {
        Version::parse(&self.version)
    }
    fn registration(mut self, root: &str) -> Value {
        let url = self.url(root);
        let download = format!(
            "{root}/download/{}/{}/{}",
            self.name, self.version, self.path
        );
        let mut groups = self.metadata["groups"].take();
        if let Some(items) = groups.as_array_mut() {
            for group in items {
                let mut id = format!("{url}#dependencyGroup");
                if let Some(framework) = group["targetFramework"].as_str() {
                    id.push('/');
                    id.push_str(&framework.to_ascii_lowercase());
                }
                group["@id"] = json!(id);
                if let Some(deps) = group.get_mut("dependencies").and_then(Value::as_array_mut) {
                    for dep in deps {
                        let name = dep["id"].as_str().unwrap_or_default().to_ascii_lowercase();
                        dep["@id"] = json!(format!("{id}/{name}"));
                    }
                }
            }
        }
        let mut entry = self.metadata["fields"].take();
        entry["@id"] = json!(url);
        entry["id"] = json!(self.name);
        entry["version"] = json!(self.version);
        entry["dependencyGroups"] = groups;
        entry["packageContent"] = json!(download);
        entry["published"] = json!(self.created_at.to_rfc3339_opts(SecondsFormat::Secs, true));
        json!({"@id":url,"packageContent":download,"catalogEntry":entry})
    }
}

// One row per version. A symbol upload must never replace the package
// manifest or appear as another version of the package.
const RELEASES: &str = "SELECT p.id,p.name,p.version,p.created_at,f.path,f.metadata
  FROM generic_packages p
  JOIN LATERAL (
     SELECT files.path,files.metadata FROM generic_package_files files
     WHERE files.package_id=p.id AND files.pending_delete_at IS NULL
       AND files.path LIKE '%.nupkg'
     ORDER BY files.id DESC LIMIT 1
  ) f ON true
  WHERE p.project_id=$1 AND p.package_type='nuget' AND p.status='default'";

async fn by_name(access: &mut Grant, name: &str, id: Option<i64>) -> WebResult<Vec<Release>> {
    let releases = sqlx::query_as(&format!(
        "{RELEASES}
        AND lower(p.name)=lower($2) AND ($3::bigint IS NULL OR p.id=$3)
        ORDER BY p.id DESC LIMIT 300"
    ))
    .bind(access.project.id)
    .bind(name)
    .bind(id)
    .fetch_all(&mut *access.tx)
    .await
    .map_err(internal)?;
    if releases.is_empty() {
        return Err(WebError(StatusCode::NOT_FOUND, "404 Packages Not Found"));
    }
    Ok(releases)
}

pub(super) async fn versions(
    State(app): State<App>,
    Path((project, name)): Path<(String, String)>,
    headers: HeaderMap,
) -> WebResult<Json<Value>> {
    let mut access = read(&app, &headers, &project).await?;
    let releases = by_name(&mut access, &name, None).await?;
    access.tx.commit().await.map_err(internal)?;
    let mut versions: Vec<_> = releases.into_iter().map(|r| r.version).collect();
    versions.sort_unstable();
    Ok(Json(json!({"versions":versions})))
}

pub(super) async fn metadata(
    State(app): State<App>,
    Path((project, name, file)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> WebResult<Json<Value>> {
    let mut access = read(&app, &headers, &project).await?;
    let root = base(&app, access.project.api_id);
    let version = file.strip_suffix(".json").ok_or_else(missing)?;
    let id = if version == "index" {
        None
    } else {
        Some(
            find(&mut access, &name, version, &headers, false)
                .await?
                .ok_or_else(package_missing)?
                .id,
        )
    };
    let mut releases = by_name(&mut access, &name, id).await?;
    access.tx.commit().await.map_err(internal)?;
    if id.is_some() {
        return Ok(Json(releases.remove(0).registration(&root)));
    }
    let lower = &releases
        .iter()
        .min_by_key(|r| r.version_key())
        .ok_or_else(missing)?
        .version;
    let upper = &releases
        .iter()
        .max_by_key(|r| r.version_key())
        .ok_or_else(missing)?
        .version;
    let mut page =
        json!({"@id":releases[0].url(&root),"lower":lower,"upper":upper,"count":releases.len()});
    page["items"] = Value::Array(
        releases
            .into_iter()
            .map(|r| r.registration(&root))
            .collect(),
    );
    Ok(Json(json!({"count":1,"items":[page]})))
}

#[derive(Deserialize)]
pub(super) struct Search {
    q: Option<String>,
    prerelease: Option<String>,
    skip: Option<String>,
    take: Option<String>,
}

pub(super) async fn query(
    State(app): State<App>,
    Path(project): Path<String>,
    Query(options): Query<Search>,
    headers: HeaderMap,
) -> WebResult<Response> {
    let mut access = read(&app, &headers, &project).await?;
    let root = base(&app, access.project.api_id);
    let invalid = |name: &str| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":format!("{name} is invalid")})),
        )
            .into_response()
    };
    let Ok(skip) = options.skip.as_deref().unwrap_or("0").parse::<i64>() else {
        return Ok(invalid("skip"));
    };
    let Ok(take) = options.take.as_deref().unwrap_or("20").parse::<i64>() else {
        return Ok(invalid("take"));
    };
    if skip < 0 {
        return Ok(invalid("skip"));
    }
    if take <= 0 {
        return Ok(invalid("take"));
    }
    let query = options.q.unwrap_or_default();
    let prerelease = match options
        .prerelease
        .as_deref()
        .unwrap_or("true")
        .to_ascii_lowercase()
        .as_str()
    {
        "true" | "1" => true,
        "false" | "0" => false,
        _ => return Ok(invalid("prerelease")),
    };
    let matching = format!(
        "{RELEASES} AND strpos(lower(p.name),lower($2))>0 AND ($3 OR strpos(p.version,'-')=0)"
    );
    let total: i64 = sqlx::query_scalar(&format!(
        "SELECT count(DISTINCT name) FROM ({matching}) AS names"
    ))
    .bind(access.project.id)
    .bind(&query)
    .bind(prerelease)
    .fetch_one(&mut *access.tx)
    .await
    .map_err(internal)?;
    let rows: Vec<Release> = sqlx::query_as(&format!(
        "WITH matches AS ({matching}),
        page AS (SELECT DISTINCT name FROM matches ORDER BY name OFFSET $4 LIMIT $5),
        recent AS (SELECT m.*,row_number() OVER (PARTITION BY m.name ORDER BY id DESC) AS position
                   FROM matches m JOIN page USING(name))
        SELECT * FROM recent WHERE position<=10 ORDER BY name,id DESC"
    ))
    .bind(access.project.id)
    .bind(&query)
    .bind(prerelease)
    .bind(skip)
    .bind(take.min(30))
    .fetch_all(&mut *access.tx)
    .await
    .map_err(internal)?;
    access.tx.commit().await.map_err(internal)?;
    let mut data = Vec::new();
    for releases in rows.chunk_by(|a, b| a.name == b.name) {
        let latest = releases
            .iter()
            .max_by_key(|r| r.version_key())
            .ok_or_else(missing)?;
        let versions: Vec<_> = releases
            .iter()
            .map(|r| json!({"@id":r.url(&root),"version":r.version,"downloads":0}))
            .collect();
        let mut hit = latest.metadata["fields"].clone();
        hit["@type"] = json!("Package");
        hit["id"] = json!(latest.name);
        hit["title"] = json!(latest.name);
        hit["version"] = json!(latest.version);
        hit["versions"] = Value::Array(versions);
        hit["totalDownloads"] = json!(0);
        hit["verified"] = json!(true);
        data.push(hit);
    }
    Ok(Json(json!({"totalHits":total,"data":data})).into_response())
}
