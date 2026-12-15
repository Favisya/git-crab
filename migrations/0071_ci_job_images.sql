ALTER TABLE ci_jobs ADD COLUMN image jsonb CHECK (image IS NULL OR jsonb_typeof(image)='object');
