CREATE TABLE navigation_project_visits (
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    visited_at timestamptz NOT NULL,
    PRIMARY KEY (username, project_id, visited_at)
);
