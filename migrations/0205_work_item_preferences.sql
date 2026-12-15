CREATE TABLE work_item_project_preferences (
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    work_item_type_id bigint NOT NULL CHECK (work_item_type_id >= 0),
    display_settings jsonb,
    sort text,
    PRIMARY KEY (username,project_id,work_item_type_id),
    CHECK (display_settings IS NULL OR jsonb_typeof(display_settings) = 'object')
);

CREATE TABLE work_item_user_preferences (
    username text PRIMARY KEY REFERENCES accounts(username) ON DELETE CASCADE,
    display_settings jsonb NOT NULL CHECK (jsonb_typeof(display_settings) = 'object')
);
