-- CE stores the board selector history and collapsed columns per user.
CREATE TABLE board_visits (
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    board_id bigint NOT NULL REFERENCES project_boards(id) ON DELETE CASCADE,
    visited_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (username, board_id)
);
CREATE INDEX board_visits_recent ON board_visits(username, visited_at DESC);

CREATE TABLE collapsed_board_lists (
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    list_id bigint NOT NULL REFERENCES project_board_lists(id) ON DELETE CASCADE,
    PRIMARY KEY (username, list_id)
);
