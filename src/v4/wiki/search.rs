use super::{access, readable_repository};
use crate::{
    App,
    access::{WebError, WebResult, identify_v4, internal},
    v4::{Pagination, bad_request, issues, project_error},
};
use axum::{
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use futures_util::TryStreamExt;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub(super) struct Search {
    scope: String,
    search: String,
    #[serde(rename = "ref")]
    reference: Option<String>,
    #[serde(flatten)]
    pagination: Pagination,
    #[serde(flatten)]
    issues: issues::search::Filters,
}

fn contexts(text: &str, term: &str) -> Vec<(usize, String)> {
    let lines: Vec<_> = text.lines().collect();
    let mut groups: Vec<(usize, usize)> = Vec::new();
    for (i, _) in lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.to_lowercase().contains(term))
    {
        let (start, end) = (i.saturating_sub(2), (i + 3).min(lines.len()));
        if let Some((_, previous_end)) = groups.last_mut()
            && start <= *previous_end
        {
            *previous_end = end;
        } else {
            groups.push((start, end));
        }
    }
    groups
        .into_iter()
        .map(|(start, end)| (start + 1, format!("{}\n", lines[start..end].join("\n"))))
        .collect()
}

pub(super) async fn find(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<Search>,
    OriginalUri(uri): OriginalUri,
) -> WebResult<Response> {
    let actor = identify_v4(&app.db, &headers).await;
    if q.scope == "issues" {
        let ctx =
            issues::Context::issue_reader_for(&app, actor.map_err(project_error)?, &id).await?;
        return q
            .issues
            .find(&app, ctx, &uri, &q.search, q.pagination)
            .await;
    }
    actor?;
    let (project, repo) = readable_repository(&app, &headers, &id).await?;
    if q.scope != "wiki_blobs" {
        return Err(bad_request(
            "Supported project search scopes are wiki_blobs and issues",
        ));
    }
    if q.search.len() > 1024 {
        return Err(bad_request("Search term exceeds the limit"));
    }
    let page = q.pagination.validate()?;
    let empty = || page.response(&app.origin, &uri, Vec::<Value>::new(), 0);
    let mut db = app.db.acquire().await.map_err(internal)?;
    match access(&mut db, repo.id, &repo.actor).await {
        Err(WebError(StatusCode::FORBIDDEN, _)) => return empty(),
        other => other?,
    }
    let term = q.search.trim().to_lowercase();
    if term.is_empty() {
        return empty();
    }
    let reference = q.reference.as_deref().unwrap_or("main");
    let latest = matches!(reference, "main" | "HEAD");
    let tip:Option<(i64,String)>=sqlx::query_as("SELECT seq,sha FROM wiki_commits WHERE project_id=$1 AND ($2 OR sha=$3) ORDER BY seq DESC LIMIT 1")
        .bind(repo.id).bind(latest).bind(reference).fetch_optional(&mut *db).await.map_err(internal)?;
    let Some((seq, sha)) = tip else {
        return empty();
    };
    let mut result = Vec::new();
    let mut total = 0u64;
    let mut response_bytes = 0usize;
    // CE emits filename matches before matches in text. Pin both selections to the same
    // committed revision and only keep the requested page in memory.
    for by_name in [true, false] {
        let mut rows=sqlx::query_as::<_,(String,String)>("SELECT file_path,content FROM (
            SELECT DISTINCT ON (slug) file_path,content,removed,slug FROM wiki_edits WHERE project_id=$1 AND seq<=$2 ORDER BY slug,seq DESC
            ) current WHERE NOT removed AND strpos(lower(CASE WHEN $4 THEN file_path ELSE content END),$3)>0 ORDER BY file_path COLLATE \"C\"")
            .bind(repo.id).bind(seq).bind(&term).bind(by_name).fetch(&mut *db);
        while let Some((file, content)) = rows.try_next().await.map_err(internal)? {
            let excerpts = if by_name {
                vec![(1, content)]
            } else {
                contexts(&content, &term)
            };
            for (start, data) in excerpts {
                total += 1;
                if total <= page.offset() || result.len() >= page.size as usize {
                    continue;
                }
                response_bytes += data.len();
                if response_bytes > 8 * 1024 * 1024 {
                    return Err(WebError(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "Search result is too large",
                    ));
                }
                let oid = if by_name {
                    let oid = repo
                        .read(&["rev-parse", "--verify", &format!("{sha}:{file}")], 128)
                        .await?;
                    Some(
                        std::str::from_utf8(&oid)
                            .map_err(internal)?
                            .trim()
                            .to_owned(),
                    )
                } else {
                    None
                };
                result.push(json!({"basename":file.rsplit_once('.').map_or(file.as_str(),|(name,_)|name),"data":data,"path":file,"filename":file,"id":oid,"ref":reference,"startline":start,"project_id":project.api_id,"group_id":null}));
            }
        }
    }
    page.response(&app.origin, &uri, result, total)
}

#[cfg(test)]
mod tests {
    use super::contexts;
    #[test]
    fn joins_overlapping_context_and_splits_distant_matches() {
        let text =
            "one\ntwo\nHit\nfour\nfive\nsix\nhit\neight\nnine\nten\neleven\ntwelve\nlast hit";
        let groups = contexts(text, "hit");
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].0, 1);
        assert_eq!(groups[1], (11, "eleven\ntwelve\nlast hit\n".into()));
    }
}
