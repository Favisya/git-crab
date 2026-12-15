CREATE TABLE ci_environments (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name varchar(255) NOT NULL,
    slug varchar(24) NOT NULL,
    tier text NOT NULL CHECK (tier IN ('production', 'staging', 'testing', 'development', 'other')),
    external_url varchar(255),
    description varchar(10000),
    state text NOT NULL DEFAULT 'available' CHECK (state IN ('available', 'stopping', 'stopped')),
    auto_stop_setting text NOT NULL DEFAULT 'always' CHECK (auto_stop_setting IN ('always', 'with_action')),
    auto_stop_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (project_id, name),
    UNIQUE (project_id, slug)
);

CREATE INDEX ci_environments_project_order ON ci_environments (project_id, id);
