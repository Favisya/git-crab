-- Distinguish a manually reopened issue from the same open issue seen at review time.
ALTER TABLE issues ADD COLUMN state_version bigint NOT NULL DEFAULT 0;
CREATE FUNCTION bump_issue_state_version() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF (OLD.closed_at IS NULL) <> (NEW.closed_at IS NULL) THEN
        NEW.state_version := OLD.state_version + 1;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER track_issue_state BEFORE UPDATE OF closed_at ON issues
    FOR EACH ROW EXECUTE FUNCTION bump_issue_state_version();

CREATE TABLE merge_issue_jobs (
    id uuid PRIMARY KEY,
    review_id uuid NOT NULL REFERENCES reviews(id),
    actor text NOT NULL REFERENCES accounts(username)
);
CREATE INDEX merge_issue_jobs_review ON merge_issue_jobs(review_id);
CREATE TABLE merge_issue_targets (
    job_id uuid NOT NULL REFERENCES merge_issue_jobs(id) ON DELETE CASCADE,
    issue_id bigint NOT NULL REFERENCES issues(id),
    state_version bigint NOT NULL,
    PRIMARY KEY (job_id,issue_id)
);
