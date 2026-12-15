//! Conan clients discover protocol v2 through v1/ping. Both protocols use
//! the project registry, with revision "0" for legacy uploads.
mod token;

use super::{
    App, WebError, WebResult, auth, bad_request, catalog, formats, internal, missing, protection,
};
use crate::access::Permission;
use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use token::Credentials;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/projects/{id}/packages/conan/{protocol}/{*resource}",
            get(fetch).put(publish).post(upload_urls).delete(remove),
        )
        .route_layer(axum::middleware::map_response(formats::challenge))
}

#[derive(Deserialize)]
struct Route {
    id: String,
    protocol: String,
    resource: String,
}

#[derive(Deserialize)]
struct Search {
    q: Option<String>,
    ignorecase: Option<bool>,
}

struct Recipe<'a> {
    name: String,
    version: &'a str,
    route: String,
}

fn component(value: &str) -> bool {
    (2..=50).contains(&value.len())
        && !value.starts_with(['.', '+', '-'])
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_+.-".contains(&c))
}

impl<'a> Recipe<'a> {
    fn parse(parts: &[&'a str]) -> WebResult<Self> {
        let [name, version, user, channel] = parts else {
            return Err(missing());
        };
        if !component(name)
            || !component(version)
            || [user, channel].iter().any(|p| **p != "_" && !component(p))
        {
            return Err(bad_request("Invalid Conan recipe"));
        }
        // An omitted channel is valid. A named channel requires a user.
        if *user == "_" && *channel != "_" {
            return Err(missing());
        }
        let reference = format!("{name}/{version}@{user}/{channel}");
        Ok(Self {
            name: reference,
            version,
            route: parts.join("/"),
        })
    }
}

fn revision(value: &str) -> bool {
    value == "0" || (matches!(value.len(), 32 | 40) && value.bytes().all(|c| c.is_ascii_hexdigit()))
}
fn binary(value: &str) -> bool {
    (1..=255).contains(&value.len()) && value.bytes().all(|v| v.is_ascii_alphanumeric())
}

struct Files<'a> {
    recipe: &'a str,
    binary: &'a str,
    revision: &'a str,
}
impl<'a> Files<'a> {
    fn new(recipe: &'a str, binary_id: &'a str, rev: &'a str) -> WebResult<Self> {
        if !revision(recipe) || (!binary_id.is_empty() && (!binary(binary_id) || !revision(rev))) {
            return Err(bad_request("Invalid Conan revision"));
        }
        Ok(Self {
            recipe,
            binary: binary_id,
            revision: rev,
        })
    }
    fn parse(protocol: &str, parts: &[&'a str]) -> WebResult<Self> {
        match (protocol, parts) {
            ("v1", ["0", "export"]) => Self::new("0", "", ""),
            ("v1", ["0", "package", id, "0"]) => Self::new("0", id, "0"),
            ("v2", ["revisions", rev, "files"]) => Self::new(rev, "", ""),
            ("v2", ["revisions", rev, "packages", id, "revisions", pkg, "files"]) => {
                Self::new(rev, id, pkg)
            }
            _ => Err(missing()),
        }
    }
    fn allows(&self, file: &str) -> bool {
        if self.binary.is_empty() {
            matches!(
                file,
                "conanfile.py" | "conanmanifest.txt" | "conan_sources.tgz" | "conan_export.tgz"
            )
        } else {
            matches!(
                file,
                "conaninfo.txt" | "conanmanifest.txt" | "conan_package.tgz"
            )
        }
    }
    fn url(&self, app: &App, access: &auth::Grant, r: &Recipe<'_>, file: &str) -> String {
        let dir = if self.binary.is_empty() {
            "export".to_string()
        } else {
            format!("package/{}/0", self.binary)
        };
        format!(
            "{}api/v4/projects/{}/packages/conan/v1/files/{}/0/{dir}/{file}",
            app.origin, access.project.api_id, r.route
        )
    }
}

impl Route {
    fn split(&self) -> WebResult<(&str, Recipe<'_>, Vec<&str>)> {
        let fields = self.resource.split('/').collect::<Vec<_>>();
        let [root, recipe @ ..] = fields.as_slice() else {
            return Err(missing());
        };
        if !matches!(
            (self.protocol.as_str(), *root),
            ("v1", "files" | "conans") | ("v2", "conans")
        ) || recipe.len() < 4
        {
            return Err(missing());
        }
        Ok((*root, Recipe::parse(&recipe[..4])?, recipe[4..].to_vec()))
    }
}

fn info(data: &[u8]) -> Value {
    let mut result = json!({});
    let mut section = "";
    for line in std::str::from_utf8(data).unwrap_or("").lines().take(2048) {
        let line = line.trim();
        if let Some(key) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = key;
        } else if !line.is_empty() && line.len() <= 1024 {
            match section {
                "settings" | "options" => {
                    if let Some((key, value)) = line.split_once('=') {
                        result[section][key] = json!(value);
                    }
                }
                "recipe_hash" => result[section] = json!(line),
                "requires" => {
                    if result[section].is_null() {
                        result[section] = json!([]);
                    }
                    if let Some(list) = result[section].as_array_mut() {
                        list.push(json!(line));
                    }
                }
                _ => {}
            }
        }
    }
    result
}

async fn publish(
    State(app): State<App>,
    Path(route): Path<Route>,
    headers: HeaderMap,
    request: Request,
) -> WebResult<Json<Value>> {
    let (root, recipe, parts) = route.split()?;
    if route.protocol == "v1" && root != "files" {
        return Err(missing());
    }
    let (file, rest) = parts.split_last().ok_or_else(missing)?;
    let address = Files::parse(&route.protocol, rest)?;
    if !address.allows(file) {
        return Err(bad_request("file_name is invalid"));
    }
    let credentials = Credentials::parse(&app, &route.id, headers)?;
    let (mut access, data) =
        formats::upload(&app, &credentials.headers, &route.id, request).await?;
    credentials.check(&access)?;
    // The v1 client probes for checksum deduplication before it sends
    // the file. Publishing that empty request would replace a valid file.
    if route.protocol == "v1"
        && credentials
            .headers
            .get("x-checksum-deploy")
            .is_some_and(|v| v == "true")
    {
        return Err(WebError(
            StatusCode::NOT_FOUND,
            "404 Non checksum storage Not Found",
        ));
    }
    let mut meta = json!({"recipe":address.recipe,"binary":address.binary,"revision":address.revision,
        "md5":format!("{:x}",md5::compute(&data))});
    if *file == "conaninfo.txt" {
        meta["info"] = info(&data);
    }
    let package = formats::upsert(&app, &mut access, "conan", &recipe.name, recipe.version).await?;
    // PackageFileFinder returns the existing file when no checksum was
    // supplied. Only v1 can append new bytes under the same file name.
    let sha1 = credentials
        .headers
        .get("x-checksum-sha1")
        .map(|v| {
            v.to_str()
                .map_err(|_| bad_request("Invalid Conan checksum"))
        })
        .transpose()?;
    let existing:Option<(i64,String)>=sqlx::query_as(
        "SELECT id,sha1 FROM generic_package_files WHERE package_id=$1 AND path=$2 AND pending_delete_at IS NULL
          AND metadata->>'recipe'=$3 AND metadata->>'binary'=$4 AND metadata->>'revision'=$5
          AND ($6::text IS NULL OR sha1=$6 OR $7) ORDER BY id DESC LIMIT 1")
        .bind(package).bind(file).bind(address.recipe).bind(address.binary).bind(address.revision)
        .bind(sha1).bind(route.protocol=="v2").fetch_optional(&mut *access.tx).await.map_err(internal)?;
    let id = match existing {
        Some((_, stored)) if sha1.is_some_and(|s| s != stored) => {
            return Err(bad_request(
                "400 Bad request - Validation failed: File name already exists for the given recipe revision, package reference, and package revision",
            ));
        }
        Some((id, _)) => id,
        None => formats::insert(&mut access, package, file, &data, &meta).await?,
    };
    let (created,sha1,md5,size):(DateTime<Utc>,String,String,i32)=sqlx::query_as(
        "SELECT created_at,sha1,metadata->>'md5',octet_length(data) FROM generic_package_files WHERE package_id=$1 AND id=$2")
        .bind(package).bind(id).fetch_one(&mut *access.tx).await.map_err(internal)?;
    access.tx.commit().await.map_err(internal)?;
    Ok(Json(
        json!({"id":id,"created_at":created,"updated_at":created,"package_id":package,
        "file_name":file,"size":size,"file_md5":md5,"file_sha1":sha1,"file_sha256":null,
        "status":"default","project_id":access.project.api_id}),
    ))
}

#[derive(sqlx::FromRow)]
struct File {
    id: i64,
    path: String,
    created_at: DateTime<Utc>,
    metadata: Value,
}
impl File {
    fn field(&self, key: &str) -> &str {
        self.metadata[key].as_str().unwrap_or("")
    }
    fn matches(&self, address: &Files<'_>) -> bool {
        self.field("recipe") == address.recipe
            && self.field("binary") == address.binary
            && self.field("revision") == address.revision
    }
}

fn revisions(
    recipe: &Recipe<'_>,
    files: &[File],
    reference: Option<(&str, &str)>,
    latest: bool,
) -> WebResult<Value> {
    let mut list = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for file in files {
        let revision = if let Some((r, id)) = reference {
            if file.field("recipe") != r || file.field("binary") != id {
                continue;
            }
            file.field("revision")
        } else {
            if !file.field("binary").is_empty() {
                continue;
            }
            file.field("recipe")
        };
        if !revision.is_empty() && seen.insert(revision) {
            list.push(json!({"revision":revision,"time":file.created_at.to_rfc3339_opts(SecondsFormat::Millis,true)}));
        }
    }
    if latest {
        return list.pop().ok_or_else(missing);
    }
    list.reverse();
    list.retain(|v| v["revision"] != "0");
    if let Some((r, id)) = reference {
        Ok(json!({"packageReference":format!("{}#{r}:{id}",recipe.name),"revisions":list}))
    } else {
        Ok(json!({"reference":recipe.name,"revisions":list}))
    }
}

fn binaries(files: &[File], rev: &str) -> Value {
    let mut result = json!({});
    for f in files
        .iter()
        .filter(|f| f.field("recipe") == rev && !f.field("binary").is_empty())
    {
        let key = f.field("binary");
        if f.path == "conaninfo.txt" && f.metadata["info"].is_object() {
            result[key] = f.metadata["info"].clone();
        } else if result[key].is_null() {
            result[key] = json!({});
        }
    }
    result
}

fn details(
    app: &App,
    access: &auth::Grant,
    recipe: &Recipe<'_>,
    files: &[File],
    version: &str,
    parts: &[&str],
) -> WebResult<Value> {
    if version == "v1" {
        let (binary_id, action) = match parts {
            ["search"] if files.is_empty() => {
                return Err(WebError(StatusCode::NOT_FOUND, "404 Package Not Found"));
            }
            ["search"] => return Ok(binaries(files, "0")),
            ["packages", id, rest @ ..] if binary(id) => (*id, rest),
            _ => ("", parts),
        };
        let address = if binary_id.is_empty() {
            Files::new("0", "", "")?
        } else {
            Files::new("0", binary_id, "0")?
        };
        let mut result = json!({});
        for file in files.iter().filter(|f| f.matches(&address)) {
            result[&file.path] = match action {
                [] => file.metadata["md5"].clone(),
                ["download_urls" | "digest"] => json!(address.url(app, access, recipe, &file.path)),
                _ => return Err(missing()),
            }
        }
        // Conan 1 treats an empty snapshot as new, but a successful digest
        // as a promise it can fetch conanmanifest.txt.
        if !action.is_empty() && result == json!({}) {
            return Err(WebError(StatusCode::NOT_FOUND, "No recipe manifest found"));
        }
        return Ok(result);
    }
    if files.is_empty() {
        return Err(WebError(StatusCode::NOT_FOUND, "404 Package Not Found"));
    }
    match parts {
        ["latest" | "revisions"] => revisions(recipe, files, None, parts[0] == "latest"),
        [
            "revisions",
            rev,
            "packages",
            id,
            action @ ("latest" | "revisions"),
        ] if revision(rev) && binary(id) => {
            revisions(recipe, files, Some((rev, id)), *action == "latest")
        }
        ["revisions", rev, "search"] if revision(rev) => Ok(binaries(files, rev)),
        ["search"] => {
            let last = revisions(recipe, files, None, true)?;
            Ok(binaries(
                files,
                last["revision"].as_str().ok_or_else(missing)?,
            ))
        }
        _ => {
            let address = Files::parse("v2", parts)?;
            let mut manifest = json!({});
            for file in files.iter().filter(|f| f.matches(&address)) {
                manifest[&file.path] = json!({});
            }
            if manifest == json!({}) {
                return Err(missing());
            }
            Ok(json!({"files":manifest}))
        }
    }
}

async fn search(access: &mut auth::Grant, query: Search) -> WebResult<Response> {
    let term = query.q.ok_or_else(|| bad_request("q is missing"))?;
    if term.chars().count() > 200 || term.matches('*').count() > 5 {
        return Err(bad_request("Invalid Conan search term"));
    }
    let mut parts = term.split(['@', '/']);
    let mut next = || parts.next().unwrap_or("");
    let (name, version, user, channel) = (next(), next(), next(), next());
    if name.is_empty() || term == "*" || (name == "*" && version == "*") {
        return Ok(Json(json!({"results":[]})).into_response());
    }
    let pattern = |v: &str| {
        v.replace('\\', "\\\\")
            .replace('_', "\\_")
            .replace('%', "\\%")
            .replace('*', "%")
    };
    let results:Vec<String>=sqlx::query_scalar(
        "SELECT p.name FROM generic_packages p WHERE p.project_id=$1 AND p.package_type='conan'
         AND p.status='default'
         AND CASE WHEN $2 THEN split_part(p.name,'/',1) ILIKE $3 ELSE split_part(p.name,'/',1) LIKE $3 END
         AND p.version LIKE $4
         AND ($5='' OR split_part(split_part(p.name,'@',2),'/',1)=$5)
         AND ($6='' OR split_part(split_part(p.name,'@',2),'/',2)=$6)
         AND EXISTS (SELECT 1 FROM generic_package_files f WHERE f.package_id=p.id AND f.pending_delete_at IS NULL)
         ORDER BY p.id DESC LIMIT 500")
         .bind(access.project.id).bind(query.ignorecase.unwrap_or(true)).bind(pattern(name))
         .bind(pattern(if version.is_empty(){"*"}else{version})).bind(user).bind(channel)
         .fetch_all(&mut *access.tx).await.map_err(internal)?;
    Ok(Json(json!({"results":results})).into_response())
}

async fn fetch(
    State(app): State<App>,
    Path(route): Path<Route>,
    Query(query): Query<Search>,
    method: Method,
    headers: HeaderMap,
) -> WebResult<Response> {
    if route.protocol == "v1" && route.resource == "ping" {
        return Ok((
            [("x-conan-server-capabilities", "revisions")],
            Json("revisions"),
        )
            .into_response());
    }
    if !matches!(route.protocol.as_str(), "v1" | "v2") {
        return Err(missing());
    }
    // The credentials endpoints challenge the client. A private recipe or
    // search request must not disclose the project to an invalid caller.
    let hide = |err: WebError| {
        if !route.resource.starts_with("users/")
            && matches!(err.0, StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND)
        {
            WebError(StatusCode::NOT_FOUND, "404 Project Not Found")
        } else {
            err
        }
    };
    let credentials = Credentials::parse(&app, &route.id, headers).map_err(hide)?;
    let mut access = formats::read(&app, &credentials.headers, &route.id)
        .await
        .map_err(hide)?;
    credentials.check(&access).map_err(hide)?;
    match route.resource.as_str() {
        "users/authenticate" => {
            let token = credentials.issue(&app, &route.id, &access)?;
            return Ok(([(header::CACHE_CONTROL, "no-store")], token).into_response());
        }
        "users/check_credentials" => {
            credentials.authenticated()?;
            return Ok("ok".into_response());
        }
        "conans/search" => return search(&mut access, query).await,
        _ => {}
    }
    let (root, recipe, parts) = route.split()?;
    let files:Vec<File>=sqlx::query_as(
        "SELECT f.id,f.path,f.created_at,f.metadata FROM generic_packages p JOIN generic_package_files f ON f.package_id=p.id
         WHERE p.project_id=$1 AND p.package_type='conan' AND p.name=$2 AND p.version=$3 AND p.status='default'
           AND f.pending_delete_at IS NULL AND f.metadata IS NOT NULL ORDER BY f.id")
         .bind(access.project.id).bind(&recipe.name).bind(recipe.version).fetch_all(&mut *access.tx).await.map_err(internal)?;
    if root == "files" || (route.protocol == "v2" && matches!(parts.as_slice(), [.., "files", _])) {
        let (filename, rest) = parts.split_last().ok_or_else(missing)?;
        let address = Files::parse(&route.protocol, rest)?;
        let id = files
            .iter()
            .rfind(|f| f.path == *filename && f.matches(&address))
            .ok_or_else(missing)?
            .id;
        return formats::download_id(access, "conan", id, &method, &credentials.headers).await;
    }
    Ok(Json(details(
        &app,
        &access,
        &recipe,
        &files,
        &route.protocol,
        &parts,
    )?)
    .into_response())
}

async fn upload_urls(
    State(app): State<App>,
    Path(route): Path<Route>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> WebResult<Json<Value>> {
    let (root, recipe, parts) = route.split()?;
    if root != "conans" || route.protocol != "v1" {
        return Err(missing());
    }
    let address = match parts.as_slice() {
        ["upload_urls"] => Files::new("0", "", "")?,
        ["packages", id, "upload_urls"] if binary(id) => Files::new("0", id, "0")?,
        _ => return Err(missing()),
    };
    let credentials = Credentials::parse(&app, &route.id, headers)?;
    let access = formats::write(&app, &credentials.headers, &route.id).await?;
    credentials.check(&access)?;
    let mut urls = json!({});
    for key in body
        .as_object()
        .ok_or_else(|| bad_request("Invalid Conan manifest"))?
        .keys()
    {
        if !address.allows(key) {
            return Err(bad_request("file_name is invalid"));
        }
        urls[key] = json!(address.url(&app, &access, &recipe, key));
    }
    Ok(Json(urls))
}

async fn remove(
    State(app): State<App>,
    Path(route): Path<Route>,
    headers: HeaderMap,
) -> WebResult<StatusCode> {
    let (root, recipe, parts) = route.split()?;
    if root != "conans" {
        return Err(missing());
    }
    let credentials = Credentials::parse(&app, &route.id, headers)?;
    let mut access =
        auth::grant(&app, &credentials.headers, &route.id, Permission::Maintain).await?;
    credentials.check(&access)?;
    let package:i64=sqlx::query_scalar("SELECT id FROM generic_packages WHERE project_id=$1 AND package_type='conan' AND name=$2 AND version=$3 AND status='default' FOR UPDATE")
        .bind(access.project.id).bind(&recipe.name).bind(recipe.version).fetch_optional(&mut *access.tx).await.map_err(internal)?.ok_or_else(missing)?;
    protection::check_delete(&app, &mut access, "conan", &recipe.name).await?;
    if route.protocol == "v1" && parts.is_empty() {
        catalog::mark_deleted(&mut access, package).await?;
    } else {
        let (revision_id, id, prev) = match (route.protocol.as_str(), parts.as_slice()) {
            ("v2", ["revisions", r]) if revision(r) => (*r, "", ""),
            ("v2", ["revisions", r, "packages", id, "revisions", prev])
                if revision(r) && binary(id) && revision(prev) =>
            {
                (*r, *id, *prev)
            }
            _ => return Err(missing()),
        };
        let rows = sqlx::query(
            "UPDATE generic_package_files SET pending_delete_at=forge_package_cleanup_at()
             WHERE package_id=$1 AND pending_delete_at IS NULL AND metadata->>'recipe'=$2
               AND ($3='' OR (metadata->>'binary'=$3 AND metadata->>'revision'=$4))",
        )
        .bind(package)
        .bind(revision_id)
        .bind(id)
        .bind(prev)
        .execute(&mut *access.tx)
        .await
        .map_err(internal)?;
        if rows.rows_affected() == 0 {
            return Err(missing());
        }
        let remaining:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM generic_package_files WHERE package_id=$1 AND pending_delete_at IS NULL)")
            .bind(package).fetch_one(&mut *access.tx).await.map_err(internal)?;
        if !remaining {
            catalog::mark_deleted(&mut access, package).await?;
        }
    }
    access.tx.commit().await.map_err(internal)?;
    Ok(StatusCode::OK)
}
