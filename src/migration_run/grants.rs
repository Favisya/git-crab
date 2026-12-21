//! Direct access on the target, compared with what the importers granted.

use super::Source;
use anyhow::{Result, ensure};
use sqlx::PgPool;

/// An importer writes a grant and its receipt in one transaction, so both sides must match at any
/// time. Projects shared with a group count as grants, because no importer creates a share.
const DIFFERENCES: &str = "
    WITH target_projects AS (
        SELECT p.id,'project '||p.api_id AS place,n.personal_owner
        FROM projects p JOIN namespaces n ON n.id=p.namespace_id WHERE p.api_id=ANY($1)
    ), target_groups AS (
        SELECT g.namespace_id AS id,'group '||g.source_group AS place,
               g.namespace_id=g.root_namespace_id AS root
        FROM gitlab_group_nodes g WHERE g.source_group=ANY($2)
    ), expected AS (
        SELECT t.place,x.username AS holder,x.access_level AS level,x.expires_at
        FROM gitlab_member_imports x JOIN target_projects t ON t.id=x.project_id
        WHERE t.personal_owner IS DISTINCT FROM x.username
        UNION ALL
        SELECT t.place,x.username,x.access_level,x.expires_at
        FROM gitlab_member_imports x JOIN target_groups t ON t.id=x.namespace_id
        WHERE NOT (t.root AND x.username IS NOT DISTINCT FROM $3)
        UNION ALL
        SELECT t.place,$3::text,50,NULL::date FROM target_groups t WHERE t.root
    ), live AS (
        SELECT t.place,m.username AS holder,forge_project_member_level(m.role) AS level,m.expires_at
        FROM members m JOIN target_projects t ON t.id=m.project_id
        UNION ALL
        SELECT t.place,m.username,m.access_level,m.expires_at
        FROM group_members m JOIN target_groups t ON t.id=m.namespace_id
        UNION ALL
        SELECT t.place,'group '||n.full_path,l.group_access,l.expires_at
        FROM project_group_links l JOIN target_projects t ON t.id=l.project_id
        JOIN namespaces n ON n.id=l.group_id
    )
    SELECT place,holder
    FROM (SELECT * FROM expected WHERE forge_membership_active(expires_at)) e
    FULL JOIN (SELECT * FROM live WHERE forge_membership_active(expires_at)) l USING (place,holder)
    WHERE (e.level,e.expires_at) IS DISTINCT FROM (l.level,l.expires_at)
    ORDER BY place,holder";

/// Refuse access that the approved export does not explain, and access that is missing.
pub(super) async fn check(db: &PgPool, source: &Source, group_owner: Option<&str>) -> Result<()> {
    let projects: Vec<_> = source.projects.keys().copied().collect();
    let groups: Vec<_> = source.namespaces.keys().copied().collect();
    let differences: Vec<(String, String)> = sqlx::query_as(DIFFERENCES)
        .bind(projects)
        .bind(groups)
        .bind(group_owner)
        .fetch_all(db)
        .await?;
    let named: Vec<_> = differences
        .iter()
        .take(5)
        .map(|(place, holder)| format!("{holder} in {place}"))
        .collect();
    ensure!(
        differences.is_empty(),
        "{} direct grants differ from the import, first {}; restore them or start again on a clean target",
        differences.len(),
        named.join(", ")
    );
    Ok(())
}
