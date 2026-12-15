CREATE TABLE navigation_pins (
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    panel text NOT NULL CHECK (panel IN ('group', 'project', 'organization')),
    item_ids text[] NOT NULL,
    PRIMARY KEY (username, panel)
);
