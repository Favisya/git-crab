ALTER TABLE ci_jobs
  ADD COLUMN node_index integer,
  ADD COLUMN node_total integer NOT NULL DEFAULT 1,
  ADD CONSTRAINT ci_jobs_parallel_nodes CHECK (
    (node_index IS NULL AND node_total = 1)
    OR (node_index IS NOT NULL AND node_total BETWEEN 1 AND 200 AND node_index BETWEEN 1 AND node_total)
  );
