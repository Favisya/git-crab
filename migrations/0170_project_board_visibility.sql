ALTER TABLE project_boards
    ADD COLUMN hide_backlog_list boolean NOT NULL DEFAULT false,
    ADD COLUMN hide_closed_list boolean NOT NULL DEFAULT false;
