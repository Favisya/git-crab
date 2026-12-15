ALTER TABLE projects ADD COLUMN build_timeout integer
    CHECK (build_timeout >= 600 AND build_timeout < 2629746);
