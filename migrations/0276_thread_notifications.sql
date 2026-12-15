-- Assignment and manual reminders remain unique; distinct notes may mention the same user.
ALTER TABLE personal_todos
    ADD COLUMN issue_note_id bigint REFERENCES issue_notes(id) ON DELETE CASCADE,
    ADD COLUMN review_note_id bigint REFERENCES review_comments(id) ON DELETE CASCADE,
    ADD CONSTRAINT todo_note_kind CHECK ((issue_note_id IS NULL OR issue_iid IS NOT NULL)
        AND (review_note_id IS NULL OR review_iid IS NOT NULL));
DROP INDEX todo_pending_issue;
DROP INDEX todo_pending_review;
CREATE UNIQUE INDEX todo_pending_issue ON personal_todos(username,project_id,issue_iid,action)
    WHERE done_at IS NULL AND issue_iid IS NOT NULL AND issue_note_id IS NULL;
CREATE UNIQUE INDEX todo_pending_review ON personal_todos(username,project_id,review_iid,action)
    WHERE done_at IS NULL AND review_iid IS NOT NULL AND review_note_id IS NULL;
CREATE UNIQUE INDEX todo_issue_note ON personal_todos(username,issue_note_id) WHERE issue_note_id IS NOT NULL;
CREATE UNIQUE INDEX todo_review_note ON personal_todos(username,review_note_id) WHERE review_note_id IS NOT NULL;

CREATE TABLE thread_subscriptions (
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    issue_iid bigint,
    review_iid bigint,
    subscribed boolean NOT NULL,
    CHECK (num_nonnulls(issue_iid,review_iid)=1),
    FOREIGN KEY(project_id,issue_iid) REFERENCES issues(project_id,iid) ON DELETE CASCADE,
    FOREIGN KEY(project_id,review_iid) REFERENCES reviews(project_id,iid) ON DELETE CASCADE,
    UNIQUE NULLS NOT DISTINCT (project_id,issue_iid,review_iid,username)
);

CREATE FUNCTION forge_thread_subscribed(viewer text,pid uuid,issue bigint,review bigint) RETURNS boolean
LANGUAGE SQL STABLE AS $$
    SELECT coalesce(
        (SELECT subscribed FROM thread_subscriptions WHERE username=viewer AND project_id=pid
           AND issue_iid IS NOT DISTINCT FROM issue AND review_iid IS NOT DISTINCT FROM review),
        EXISTS(SELECT FROM personal_todos t LEFT JOIN issue_notes n ON n.id=t.issue_note_id
          WHERE t.username=viewer AND t.project_id=pid AND (t.issue_iid=issue OR t.review_iid=review)
            AND t.action IN ('mentioned','directly_addressed')
            AND (n.internal IS NOT TRUE OR forge_can_read_internal_issue_notes(viewer,pid)))
        OR EXISTS(SELECT FROM issues i WHERE i.project_id=pid AND i.iid=issue AND (
            i.author=viewer
            OR EXISTS(SELECT FROM issue_assignees a WHERE a.project_id=pid AND a.issue_iid=issue AND coalesce(a.member_name,a.owner_name)=viewer)
            OR EXISTS(SELECT FROM issue_notes n WHERE n.issue_id=i.id AND n.author=viewer
              AND (NOT n.internal OR forge_can_read_internal_issue_notes(viewer,pid)))))
        OR EXISTS(SELECT FROM reviews r WHERE r.project_id=pid AND r.iid=review AND (
            r.author=viewer
            OR EXISTS(SELECT FROM review_assignees a WHERE a.project_id=pid AND a.review_iid=review AND coalesce(a.member_name,a.owner_name)=viewer)
            OR EXISTS(SELECT FROM review_comments n WHERE n.review_id=r.id AND n.author=viewer)
            OR EXISTS(SELECT FROM review_reviewers x WHERE x.project_id=pid AND x.review_iid=review AND x.username=viewer)
            OR EXISTS(SELECT FROM review_approvals a WHERE a.review_id=r.id AND a.username=viewer))))
$$;

-- References, not snapshots: deletion cancels delivery, retry reads the current visible text.
CREATE TABLE notification_deliveries (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    issue_iid bigint,
    review_iid bigint,
    issue_note_id bigint REFERENCES issue_notes(id) ON DELETE CASCADE,
    review_note_id bigint REFERENCES review_comments(id) ON DELETE CASCADE,
    author text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    event text NOT NULL,
    revision timestamptz NOT NULL,
    mentioned boolean NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    attempts integer NOT NULL DEFAULT 0,
    next_attempt timestamptz DEFAULT now(),
    sent_at timestamptz,
    reply_digest bytea UNIQUE,
    unsubscribe_digest bytea UNIQUE,
    CHECK (num_nonnulls(issue_iid,review_iid)=1),
    FOREIGN KEY(project_id,issue_iid) REFERENCES issues(project_id,iid) ON DELETE CASCADE,
    FOREIGN KEY(project_id,review_iid) REFERENCES reviews(project_id,iid) ON DELETE CASCADE,
    UNIQUE NULLS NOT DISTINCT (project_id,issue_iid,review_iid,issue_note_id,review_note_id,event,revision,username)
);
CREATE INDEX notification_due ON notification_deliveries(next_attempt,id) WHERE next_attempt IS NOT NULL;
CREATE TABLE incoming_note_messages (
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    message_digest bytea NOT NULL,
    received_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (username,message_digest)
);

-- Project settings override the closest group with a non-global level.
-- Email addresses can be overridden on a group independently of the level.
CREATE FUNCTION forge_notification_settings(viewer text,pid uuid)
RETURNS TABLE(level text,events jsonb,address text,own_activity boolean)
LANGUAGE SQL STABLE AS $$
    WITH RECURSIVE ancestors AS (
        SELECT namespace_id AS id,1 AS depth FROM projects WHERE id=pid
        UNION ALL
        SELECT n.parent_id,a.depth+1 FROM ancestors a JOIN namespaces n ON n.id=a.id WHERE n.parent_id IS NOT NULL
    ), scoped AS (
        SELECT s.*,coalesce(a.depth,0) AS depth FROM account_scoped_notification_settings s
        LEFT JOIN ancestors a ON a.id=s.namespace_id
        WHERE s.username=viewer AND (s.project_id=pid OR a.id IS NOT NULL)
    )
    SELECT coalesce(s.level,nullif(g.level,'global'),'participating'),coalesce(s.events,g.events,'{}'),
       coalesce((SELECT notification_email FROM scoped WHERE notification_email IS NOT NULL ORDER BY depth LIMIT 1),
          u.notification_email,u.primary_email),u.notified_of_own_activity
    FROM accounts u LEFT JOIN account_notification_settings g USING(username)
    LEFT JOIN (SELECT level,events FROM scoped WHERE level<>'global' ORDER BY depth LIMIT 1) s ON true
    WHERE u.username=viewer AND (u.login_locked_until IS NULL OR u.login_locked_until<=statement_timestamp())
$$;

CREATE FUNCTION forge_thread_visible(viewer text,pid uuid,issue bigint,review bigint,note bigint)
RETURNS boolean LANGUAGE SQL STABLE AS $$
    SELECT CASE WHEN issue IS NOT NULL THEN
        EXISTS(SELECT FROM forge_readable_issues(viewer,pid) i WHERE i.iid=issue AND
            (note IS NULL OR EXISTS(SELECT FROM issue_notes n WHERE n.id=note AND n.issue_id=i.id
               AND (NOT n.internal OR forge_can_read_internal_issue_notes(viewer,pid)))))
        ELSE EXISTS(SELECT FROM forge_readable_projects(viewer) p JOIN reviews r ON r.project_id=p.id
             WHERE p.id=pid AND r.iid=review AND forge_merge_requests_available(pid,viewer)) END
$$;

CREATE FUNCTION forge_mail_address(viewer text,pid uuid,issue bigint,review bigint,actor text,action text,mentioned boolean)
RETURNS text LANGUAGE SQL STABLE AS $$
    SELECT prefs.address FROM forge_notification_settings(viewer,pid) prefs JOIN accounts u ON u.username=viewer
    LEFT JOIN thread_subscriptions sub ON sub.username=viewer AND sub.project_id=pid
       AND (sub.issue_iid=issue OR sub.review_iid=review)
    WHERE (viewer<>actor OR prefs.own_activity)
       AND ((lower(u.primary_email)=lower(prefs.address) AND u.primary_email_verified_at IS NOT NULL)
           OR EXISTS(SELECT FROM account_secondary_emails e WHERE e.username=viewer
               AND e.confirmed_at IS NOT NULL AND lower(e.email)=lower(prefs.address)))
       AND (sub.subscribed OR (prefs.level<>'disabled' AND
           (mentioned OR (sub.subscribed IS NULL AND (prefs.level='watch'
               OR (prefs.level='custom' AND prefs.events->>action='true')
               OR (prefs.level IN ('participating','custom') AND forge_thread_subscribed(viewer,pid,issue,review)))))))
$$;
