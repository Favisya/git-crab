use super::*;
use sha2::{Digest, Sha256};

pub(super) async fn image(
    State(app): State<App>,
    Path((owner, repo, design, sha)): Path<(String, String, i64, String)>,
    headers: HeaderMap,
) -> WebResult<Response> {
    let actor = crate::v4::viewer(&app, &headers).await?;
    let (filename,oid,content):(String,String,Vec<u8>)=sqlx::query_as(
        "SELECT d.filename,a.oid,a.content FROM issue_designs d
         JOIN issue_design_versions v ON v.issue_id=d.issue_id AND v.sha=$5
         JOIN LATERAL forge_issue_designs($1,forge_project_for_route($2,$3),d.issue_id,v.id) f ON f.design_id=d.id
         JOIN issue_design_actions a ON a.design_id=d.id AND a.version_id=f.action_version
         WHERE d.id=$4")
        .bind(actor).bind(owner).bind(repo).bind(design).bind(sha)
        .fetch_optional(&app.db).await.map_err(internal)?.ok_or_else(missing)?;
    if format!("{:x}", Sha256::digest(&content)) != oid {
        return Err(missing());
    }
    let mime = mime_guess::from_path(filename).first_or_octet_stream();
    let mime = match mime.essence_str() {
        s @ ("image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/avif"
        | "image/bmp") => s,
        _ => "application/octet-stream",
    };
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; sandbox",
            ),
        ],
        content,
    )
        .into_response())
}
