ALTER TABLE ci_jobs ALTER COLUMN bridge_path TYPE text[]
    USING CASE WHEN bridge_path IS NOT NULL THEN ARRAY[bridge_path] END;
ALTER TABLE ci_jobs RENAME COLUMN bridge_path TO bridge_paths;
ALTER TABLE ci_jobs ADD CHECK (bridge_paths IS NULL OR
    (cardinality(bridge_paths) BETWEEN 1 AND 3 AND array_position(bridge_paths,NULL) IS NULL));
