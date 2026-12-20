-- The same CE work item preference applies to a project or a group.
ALTER TABLE work_item_project_preferences RENAME TO work_item_namespace_preferences;
ALTER TABLE work_item_namespace_preferences
    DROP CONSTRAINT work_item_project_preferences_pkey,
    ALTER COLUMN project_id DROP NOT NULL,
    ADD COLUMN group_id bigint REFERENCES namespaces(id) ON DELETE CASCADE,
    ADD CHECK (num_nonnulls(project_id, group_id) = 1),
    ADD UNIQUE NULLS NOT DISTINCT (username, project_id, group_id, work_item_type_id);
