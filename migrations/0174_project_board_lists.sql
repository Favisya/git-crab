ALTER TABLE project_boards
    ADD UNIQUE (project_id, id);

CREATE TABLE project_board_lists (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL,
    board_id bigint NOT NULL,
    label_id bigint NOT NULL,
    position bigint NOT NULL CHECK (position >= 0),
    FOREIGN KEY (project_id, board_id) REFERENCES project_boards(project_id, id) ON DELETE CASCADE,
    FOREIGN KEY (project_id, label_id) REFERENCES project_labels(project_id, id) ON DELETE CASCADE,
    UNIQUE (board_id, label_id),
    UNIQUE (board_id, position)
);
CREATE INDEX project_board_lists_label ON project_board_lists(project_id, label_id);
