-- Validate the native CE note on the synthetic marker. Accept only the
-- supported title transition, never arbitrary markup from a source note.
WITH history AS (
    SELECT i.project_id,i.iid,i.id AS issue,i.title AS new_title,u.username AS author,
           u.id AS user_id,n.created_at,n.note,n.system,n.internal,n.imported_from,
           n.discussion_id,m.action,count(*) OVER () AS total
    FROM issues i JOIN notes n ON n.noteable_id=i.id AND n.noteable_type='Issue'
    LEFT JOIN system_note_metadata m ON m.note_id=n.id
    LEFT JOIN users u ON u.id=n.author_id AND u.id=i.author_id
    WHERE i.project_id=:'project' AND i.iid=:'iid' AND i.title=:'title'
)
SELECT json_build_object('project',project_id,'issue',issue,'iid',iid,'user_id',user_id,
    'author',author,'old_title','Origin pending','new_title',new_title,
    'created_at',to_char(created_at,'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'))
FROM history
WHERE total=1 AND system AND NOT internal AND imported_from=0
    AND author IS NOT NULL AND isfinite(created_at)
    AND discussion_id ~ '^[0-9a-f]{40}$' AND action='title'
    AND note='<p>changed title from <code class="idiff"><span class="idiff left right deletion">Origin pending</span></code> to <code class="idiff"><span class="idiff left right addition">' || new_title || '</span></code></p>';
