CREATE TABLE project_boards (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 255)
);
CREATE INDEX project_boards_project_id ON project_boards(project_id, id);
