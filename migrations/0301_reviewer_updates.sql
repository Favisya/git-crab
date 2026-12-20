-- Only the MR's numeric ID crosses processes. PostgreSQL queues NOTIFY until
-- commit and folds identical messages from the same transaction, e.g. when
-- withdrawing approval also changes the reviewer's unapproved_sha.
CREATE FUNCTION forge_reviewers_changed() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    mr_id bigint;
BEGIN
    IF TG_TABLE_NAME = 'review_reviewers' THEN
        SELECT api_id INTO mr_id FROM reviews
        WHERE project_id = coalesce(NEW.project_id, OLD.project_id)
          AND iid = coalesce(NEW.review_iid, OLD.review_iid);
    ELSE
        -- An approval changes the sidebar only for the assigned reviewer.
        SELECT r.api_id INTO mr_id
        FROM reviews r JOIN review_reviewers v ON v.project_id = r.project_id AND v.review_iid = r.iid
        WHERE r.id = coalesce(NEW.review_id, OLD.review_id)
          AND v.username = coalesce(NEW.username, OLD.username);
    END IF;
    IF mr_id IS NOT NULL THEN
        PERFORM pg_notify('forge_mr_reviewers', mr_id::text);
    END IF;
    RETURN NULL;
END;
$$;

CREATE TRIGGER forge_reviewer_assignment
AFTER INSERT OR DELETE OR UPDATE OF username, unapproved_sha ON review_reviewers
FOR EACH ROW EXECUTE FUNCTION forge_reviewers_changed();

CREATE TRIGGER forge_reviewer_approval
AFTER INSERT OR DELETE OR UPDATE OF head_sha ON review_approvals
FOR EACH ROW EXECUTE FUNCTION forge_reviewers_changed();
