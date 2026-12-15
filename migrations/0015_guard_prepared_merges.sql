-- Older releases can still have an in-flight Git child without a generation check.
ALTER TABLE merge_issue_jobs ADD COLUMN guarded boolean NOT NULL DEFAULT false;
