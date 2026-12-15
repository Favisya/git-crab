ALTER TABLE ci_jobs ADD COLUMN cache jsonb NOT NULL DEFAULT '[]'
    CHECK (jsonb_typeof(cache) = 'array');
ALTER TABLE projects
    ADD COLUMN ci_separated_caches boolean NOT NULL DEFAULT true,
    ADD COLUMN jobs_cache_index integer CHECK (jobs_cache_index > 0);
