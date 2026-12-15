-- Earlier versions kept only the insertion order of review comments.
ALTER TABLE review_comments
    ADD COLUMN created_at timestamptz,
    ADD COLUMN updated_at timestamptz;
ALTER TABLE review_comments
    ALTER COLUMN created_at SET DEFAULT now(),
    ALTER COLUMN updated_at SET DEFAULT now();
