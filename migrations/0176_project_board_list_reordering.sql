ALTER TABLE project_board_lists
    DROP CONSTRAINT project_board_lists_board_id_position_key,
    ADD CONSTRAINT project_board_lists_board_id_position_key
        UNIQUE (board_id, position) DEFERRABLE INITIALLY IMMEDIATE;
