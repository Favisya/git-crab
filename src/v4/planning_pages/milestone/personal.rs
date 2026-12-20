//! Dashboard::MilestonesController lists milestones from projects and groups
//! the current user belongs to. Public discovery belongs to Explore.
use super::*;
use axum::http::Uri;

const URL: &str = "/dashboard/milestones";
const MINE: &str = "WITH visible AS (
    SELECT p.id, p.owner || '/' || p.name AS path,
        n.name || ' / ' || p.display_name AS owner,
        greatest(p.direct_level,p.group_level) >= 15 AS editable
    FROM project_membership p JOIN namespaces n ON n.id=p.namespace_id
    WHERE p.actor=$2 AND forge_issues_available(p.id,$2)
), mine AS (
    SELECT m.*, coalesce(p.path,'groups/' || n.full_path) AS path,
        coalesce(p.owner,n.name) AS owner,
        coalesce(p.editable,gm.access_level >= 15 AND NOT forge_group_archived(n.id)) AS editable
    FROM project_milestones m LEFT JOIN visible p ON p.id=m.project_id
    LEFT JOIN namespace_membership gm ON gm.namespace_id=m.group_id AND gm.actor=$2
    LEFT JOIN namespaces n ON n.id=gm.namespace_id
    WHERE (p.id IS NOT NULL OR (n.kind='group' AND NOT forge_group_pending_deletion(n.id)))
        AND strpos(lower(m.title), lower($1))>0
)";

#[derive(sqlx::FromRow)]
struct Entry {
    #[sqlx(flatten)]
    milestone: Milestone,
    path: String,
    owner: String,
    editable: bool,
}

pub(in crate::v4) async fn dashboard(app: &App, actor: &str, uri: &Uri) -> WebResult<String> {
    if actor.is_empty() {
        return Err(missing());
    }
    let Query(filters) =
        Query::<Filters>::try_from_uri(uri).map_err(|_| bad_request("Invalid filters"))?;
    let page = filters.paging.validate()?;
    let state = state(&filters);
    let mut tx = issues::snapshot(&app.db).await?;
    let (opened, closed, projects): (i64, i64, bool) = sqlx::query_as(&format!(
        "{MINE} SELECT count(*) FILTER(WHERE state='active'),count(*) FILTER(WHERE state='closed'),
           EXISTS(SELECT FROM visible) FROM mine"
    ))
    .bind(&filters.search)
    .bind(actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let records = sqlx::query_as::<_, Entry>(&format!(
        "{MINE} SELECT m.*,coalesce(i.issues,0) AS issues,coalesce(i.done,0) AS done,
         coalesce(r.reviews,0) AS reviews FROM mine m {COUNTS}
         WHERE $3='all' OR (m.state='active')=($3='opened')
         ORDER BY m.due_date DESC NULLS LAST,m.id DESC LIMIT $4 OFFSET $5"
    ))
    .bind(&filters.search)
    .bind(actor)
    .bind(state)
    .bind(i64::from(page.size))
    .bind(page.offset() as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let dropdown = if projects {
        format!(
            r#"<div class="js-new-resource-dropdown" data-username="{}"></div>"#,
            escape(actor)
        )
    } else {
        String::new()
    };
    let body = if opened + closed == 0 && filters.search.is_empty() {
        format!(
            include_str!("../../../../web/planning/milestones_empty.html"),
            create = ""
        )
    } else {
        let total = match state {
            "closed" => closed,
            "all" => opened + closed,
            _ => opened,
        };
        let rows = records
            .iter()
            .map(|r| {
                r.milestone
                    .row(&escape(&r.path), &escape(&r.owner), r.editable, true)
            })
            .collect::<String>();
        format!(
            r#"<div class="gl-flex gl-flex-wrap gl-items-center gl-flex-wrap-reverse gl-border-b">{tabs}{search}</div>
<div class="milestones"><ul class="content-list">{rows}</ul>{pagination}</div>"#,
            tabs = tabs(URL, state, opened, closed),
            search = search(URL, state, "due_date_desc", &filters),
            pagination = filters.pagination(&page, total)
        )
    };
    Ok(format!(
        include_str!("../../../../web/planning/dashboard.html"),
        dropdown = dropdown,
        body = body
    ))
}
