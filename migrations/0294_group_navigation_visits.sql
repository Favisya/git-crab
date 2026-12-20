-- A CE namespace visit records one project or one group, including groups
-- that do not have a visible project. Keep the existing project history.
ALTER TABLE navigation_project_visits RENAME TO navigation_namespace_visits;
ALTER TABLE navigation_namespace_visits
    DROP CONSTRAINT navigation_project_visits_pkey,
    ALTER COLUMN project_id DROP NOT NULL,
    ADD COLUMN group_id bigint REFERENCES namespaces(id) ON DELETE CASCADE,
    ADD CHECK (num_nonnulls(project_id, group_id) = 1),
    ADD UNIQUE NULLS NOT DISTINCT (username, project_id, group_id, visited_at);
