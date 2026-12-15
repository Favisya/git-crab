-- Run with psql -X -qAt -v ON_ERROR_STOP=1 -v project_id=... on a CE 19.6.2 source snapshot.
BEGIN TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY;
SET LOCAL TIME ZONE 'UTC';
SELECT json_build_object('kind','project','project',id,'path',path) FROM projects WHERE id=:'project_id'::bigint;
WITH records(kind,id,project,iid,title,created_at) AS (
    SELECT 'issues',id,project_id,iid,NULL::text,created_at FROM issues WHERE project_id=:'project_id'::bigint
    UNION ALL SELECT 'merge_requests',id,target_project_id,iid,NULL,created_at FROM merge_requests WHERE target_project_id=:'project_id'::bigint
    UNION ALL SELECT 'milestones',id,project_id,iid,NULL,created_at FROM milestones WHERE project_id=:'project_id'::bigint AND group_id IS NULL
    UNION ALL SELECT 'labels',id,project_id,NULL,title,created_at FROM labels WHERE project_id=:'project_id'::bigint AND group_id IS NULL AND type='ProjectLabel'
)
SELECT json_build_object('kind',kind,'project',project,'id',id,'iid',iid,'title',title,
                         'created_ms',floor(extract(epoch FROM created_at)*1000)::bigint)
FROM records ORDER BY kind,id;
SELECT json_build_object('kind','notes','project',project_id,'id',id,'parent',noteable_id,
                         'parent_type',noteable_type,'actor',author_id,'thread',discussion_id,
                         'restricted',(internal OR coalesce(confidential,false)),
                         'created_ms',floor(extract(epoch FROM created_at)*1000)::bigint)
FROM notes WHERE project_id=:'project_id'::bigint AND noteable_type IN ('Issue','MergeRequest') ORDER BY id;
SELECT json_build_object('kind','project_members','project',m.source_id,'id',m.id,'user',m.user_id,
                         'level',m.access_level,'expires',m.expires_at,
                         'restricted',NOT coalesce(u.state='active' AND coalesce(u.user_type,0)=0
                             AND m.state=0 AND m.invite_token IS NULL AND m.requested_at IS NULL
                             AND (m.invite_email IS NULL OR m.invite_accepted_at IS NOT NULL)
                             AND NOT m.ldap AND NOT m.override AND m.member_role_id IS NULL,false),
                         'created_ms',floor(extract(epoch FROM m.created_at)*1000)::bigint)
FROM members m LEFT JOIN users u ON u.id=m.user_id
WHERE m.source_type='Project' AND m.source_id=:'project_id'::bigint ORDER BY m.id;
COMMIT;
