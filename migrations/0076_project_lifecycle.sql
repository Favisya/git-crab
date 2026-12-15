ALTER TABLE projects ADD COLUMN archived boolean NOT NULL DEFAULT false,
    ADD COLUMN deletion_marked_at timestamptz,
    ADD COLUMN original_slug text,
    ADD COLUMN original_title text,
    ADD CONSTRAINT consistent_deletion_marker CHECK ((deletion_marked_at IS NULL) = (original_slug IS NULL));
