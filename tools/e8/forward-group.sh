# shellcheck shell=bash
# Round A leaves one empty, private, top-level group scheduled for deletion.
# Require agreement between CE's legacy schedule and its namespace state.
ce -v name="$E7_LABEL-team" -v owner="$owner" -v uid="$(jq -er .owner.id "$E7_CE_CREDS")" > "$source/group" <<'SQL'
SELECT json_build_object('id',n.id,'full_path',n.path,'original_path',old.path,
    'owner_id',m.user_id,'owner',u.username,'joined_at',m.created_at AT TIME ZONE 'UTC',
    'created_at',n.created_at AT TIME ZONE 'UTC','updated_at',n.updated_at AT TIME ZONE 'UTC',
    'marked_at',d.deletion_scheduled_at,'marked_on',s.marked_for_deletion_on,
    'delete_on',s.marked_for_deletion_on + a.deletion_adjourned_period)
FROM namespaces n
JOIN namespace_details d ON d.namespace_id=n.id
JOIN group_deletion_schedules s ON s.group_id=n.id AND s.user_id=d.creator_id
JOIN members m ON m.source_type='Namespace' AND m.source_id=n.id AND m.user_id=s.user_id
JOIN users u ON u.id=m.user_id AND u.id=:'uid' AND u.username=:'owner'
JOIN routes r ON r.source_type='Namespace' AND r.source_id=n.id AND r.path=n.path
JOIN redirect_routes old ON old.source_type='Namespace' AND old.source_id=n.id AND old.path=:'name'
CROSS JOIN application_settings a
WHERE n.type='Group' AND n.parent_id IS NULL AND n.visibility_level=0 AND n.state=2
  AND n.path=old.path||'-deletion_scheduled-'||n.id AND n.name=n.path
  AND d.state_metadata->>'deletion_scheduled_by_user_id'=s.user_id::text
  AND (d.deletion_scheduled_at AT TIME ZONE 'UTC')::date=s.marked_for_deletion_on
  AND m.type='GroupMember' AND m.member_namespace_id=n.id AND m.state=0 AND m.access_level=50
  AND m.expires_at IS NULL AND m.requested_at IS NULL AND m.invite_token IS NULL AND m.member_role_id IS NULL
  AND NOT EXISTS (SELECT FROM members WHERE source_type='Namespace' AND source_id=n.id AND id<>m.id)
  AND NOT EXISTS (SELECT FROM namespaces WHERE parent_id=n.id)
  AND NOT EXISTS (SELECT FROM custom_emoji WHERE namespace_id=n.id)
  AND NOT EXISTS (SELECT FROM projects WHERE namespace_id=n.id)
  AND NOT EXISTS (SELECT FROM project_group_links WHERE group_id=n.id)
  AND NOT EXISTS (SELECT FROM group_group_links WHERE n.id IN (shared_group_id,shared_with_group_id));
SQL
jq -se 'length==1' "$source/group" >/dev/null

# Install the schedule and the sole membership atomically, before starting Forge.
target_db -v label="$E7_LABEL" -v group="$(<"$source/group")" <<'SQL'
BEGIN;
WITH src AS (
    SELECT g.* FROM jsonb_to_record(:'group'::jsonb) AS g(
        id bigint, full_path text, original_path text, owner_id bigint, owner text, joined_at timestamptz,
        created_at timestamptz, updated_at timestamptz, marked_at timestamptz, marked_on date, delete_on date)
    JOIN gitlab_account_imports a ON a.source_instance=:'label' AND a.source_user=g.owner_id AND a.username=g.owner
    WHERE g.delete_on=g.marked_on+forge_deletion_days() AND g.delete_on>CURRENT_DATE
      AND g.marked_at<=now() AND NOT EXISTS (SELECT FROM namespaces WHERE kind='group')
), restored AS (
    INSERT INTO namespaces(id,kind,path,name,visibility,created_at,updated_at,deletion_marked_at,
        deletion_marked_by,deletion_original_name,deletion_original_path) OVERRIDING SYSTEM VALUE
    SELECT id,'group',full_path,full_path,'private',created_at,updated_at,marked_at,owner,original_path,original_path
    FROM src RETURNING id
)
INSERT INTO group_members(namespace_id,username,access_level,created_at)
SELECT id,owner,50,joined_at FROM restored JOIN src USING(id)
RETURNING namespace_id \gset
SELECT setval(pg_get_serial_sequence('namespaces','id'),max(id)) FROM namespaces \gset
COMMIT;
SQL
