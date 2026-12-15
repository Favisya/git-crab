CREATE TABLE work_item_saved_views (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    author text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    last_updated_by text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 140),
    description text CHECK (char_length(description) <= 140),
    filters jsonb NOT NULL CHECK (jsonb_typeof(filters) = 'object'),
    display_settings jsonb NOT NULL CHECK (jsonb_typeof(display_settings) = 'object'),
    sort text NOT NULL,
    is_private boolean NOT NULL DEFAULT true,
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id,id)
);
CREATE INDEX work_item_saved_views_project ON work_item_saved_views(project_id,updated_at,id);

CREATE TABLE work_item_saved_view_subscriptions (
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    project_id uuid NOT NULL,
    saved_view_id bigint NOT NULL,
    subscribed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (username,project_id,saved_view_id),
    FOREIGN KEY (project_id,saved_view_id) REFERENCES work_item_saved_views(project_id,id) ON DELETE CASCADE
);
