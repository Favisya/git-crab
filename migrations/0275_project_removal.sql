ALTER TABLE projects
    ADD COLUMN deletion_marked_by text REFERENCES accounts(username) ON DELETE SET NULL,
    ADD COLUMN purge_requested boolean NOT NULL DEFAULT false,
    ADD CHECK (deletion_marked_at IS NOT NULL OR NOT purge_requested);

CREATE INDEX project_deletions_due ON projects(deletion_marked_at)
    WHERE deletion_marked_at IS NOT NULL;

-- A repository cannot be removed before its database transaction commits.
-- Retain only the immutable storage identifier until the filesystem catches up.
CREATE TABLE pending_repository_removals (
    project_id uuid PRIMARY KEY,
    queued_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

-- Original metadata predates project deletion. Owner rows may only disappear
-- along with their children. Cross-project fork sources are detached explicitly.
ALTER TABLE members DROP CONSTRAINT members_project_id_fkey,
    ADD FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE;
ALTER TABLE reviews DROP CONSTRAINT reviews_project_id_fkey,
    ADD FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE;
ALTER TABLE review_counters DROP CONSTRAINT review_counters_project_id_fkey,
    ADD FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE;
ALTER TABLE review_comments DROP CONSTRAINT review_comments_review_id_fkey,
    ADD FOREIGN KEY (review_id) REFERENCES reviews(id) ON DELETE CASCADE;
ALTER TABLE issues DROP CONSTRAINT issues_project_id_fkey,
    ADD FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE;
ALTER TABLE issue_notes DROP CONSTRAINT issue_notes_issue_id_fkey,
    ADD FOREIGN KEY (issue_id) REFERENCES issues(id) ON DELETE CASCADE;
ALTER TABLE issue_counters DROP CONSTRAINT issue_counters_project_id_fkey,
    ADD FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE;
ALTER TABLE merge_issue_jobs DROP CONSTRAINT merge_issue_jobs_review_id_fkey,
    ADD FOREIGN KEY (review_id) REFERENCES reviews(id) ON DELETE CASCADE;
ALTER TABLE merge_issue_targets DROP CONSTRAINT merge_issue_targets_issue_id_fkey,
    ADD FOREIGN KEY (issue_id) REFERENCES issues(id) ON DELETE CASCADE;
ALTER TABLE merge_closing_links DROP CONSTRAINT merge_closing_links_issue_id_fkey,
    DROP CONSTRAINT merge_closing_links_review_id_fkey,
    ADD FOREIGN KEY (issue_id) REFERENCES issues(id) ON DELETE CASCADE,
    ADD FOREIGN KEY (review_id) REFERENCES reviews(id) ON DELETE CASCADE;
ALTER TABLE project_labels DROP CONSTRAINT project_labels_project_id_fkey,
    ADD FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE;
ALTER TABLE project_milestones DROP CONSTRAINT project_milestones_project_id_fkey,
    ADD FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE;
ALTER TABLE milestone_counters DROP CONSTRAINT milestone_counters_project_id_fkey,
    ADD FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE;
