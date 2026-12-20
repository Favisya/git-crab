BEGIN;
CREATE TEMP TABLE expected_edit ON COMMIT DROP AS
SELECT i.id AS issue_id,a.username AS author,e.created_at,e.old_title,e.new_title
FROM json_to_record(:'edit'::json) e(project bigint,issue bigint,iid bigint,user_id bigint,
    author text,created_at timestamptz,old_title text,new_title text)
JOIN gitlab_issue_imports r ON r.source_project=e.project AND r.source_issue=e.issue
JOIN issues i ON i.id=r.issue_id AND i.project_id=r.target_project AND i.iid=e.iid AND i.title=e.new_title
JOIN gitlab_account_imports a ON a.source_instance=:'label' AND a.source_user=e.user_id
    AND a.username=e.author AND a.username=i.author;
\if :write
LOCK TABLE issue_edit_events IN SHARE ROW EXCLUSIVE MODE;
INSERT INTO issue_edit_events(issue_id,author,created_at,old_title,new_title)
SELECT * FROM expected_edit WHERE NOT EXISTS (SELECT FROM issue_edit_events);
\endif
DO $$
BEGIN
    IF (SELECT count(*) FROM expected_edit)<>1 OR (SELECT count(*) FROM issue_edit_events)<>1
        OR EXISTS (TABLE expected_edit EXCEPT ALL
            SELECT issue_id,author,created_at,old_title,new_title FROM issue_edit_events)
    THEN RAISE EXCEPTION 'Divergent issue edit history'; END IF;
END $$;
COMMIT;
