-- NULL retains the pre-existing per-request strategy selection.
ALTER TABLE projects ADD COLUMN merge_method text CHECK(merge_method IN ('ff','merge','rebase_merge'));
CREATE OR REPLACE VIEW project_access AS
SELECT p.id,p.api_id,p.name,p.owner,p.default_branch,g.actor,
       CASE greatest(g.direct_level,g.group_level) WHEN 50 THEN 'owner' WHEN 40 THEN 'maintainer' WHEN 30 THEN 'writer' ELSE 'reader' END AS role,
       coalesce(p.display_name,p.name) AS display_name,p.description,p.require_resolved_discussions,
       p.namespace_id,g.direct_level,g.group_level,p.squash_option,p.merge_method
FROM projects p JOIN (SELECT id,actor,max(direct_level) AS direct_level,max(group_level) AS group_level
    FROM project_grants GROUP BY id,actor) g ON g.id=p.id;


ALTER TABLE gitlab_project_merge_settings
    ADD COLUMN merge_method text CHECK(merge_method IN ('ff','merge','rebase_merge')),
    DROP CONSTRAINT gitlab_project_merge_settings_check,
    ADD CHECK (squash_option IS NOT NULL OR require_resolved_discussions IS NOT NULL OR merge_method IS NOT NULL);
