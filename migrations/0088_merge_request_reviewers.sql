CREATE TABLE review_reviewers (
    project_id uuid NOT NULL,
    review_iid bigint NOT NULL,
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    unapproved_sha text,
    PRIMARY KEY(project_id, review_iid),
    FOREIGN KEY(project_id, review_iid) REFERENCES reviews(project_id, iid) ON DELETE CASCADE
);
CREATE INDEX review_reviewers_by_user ON review_reviewers(username);

CREATE OR REPLACE FUNCTION forge_prune_assignments(who text) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM issue_assignees x WHERE coalesce(x.member_name,x.owner_name)=who
        AND NOT EXISTS(SELECT FROM project_access a WHERE a.id=x.project_id AND a.actor=who);
    DELETE FROM review_assignees x WHERE coalesce(x.member_name,x.owner_name)=who
        AND NOT EXISTS(SELECT FROM project_access a WHERE a.id=x.project_id AND a.actor=who);
    DELETE FROM review_reviewers x WHERE x.username=who
        AND NOT EXISTS(SELECT FROM forge_readable_projects(who) p WHERE p.id=x.project_id);
END $$;
