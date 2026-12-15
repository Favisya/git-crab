CREATE TABLE user_callout_dismissals (
    username text NOT NULL REFERENCES accounts(username) ON UPDATE CASCADE ON DELETE CASCADE,
    feature_name text NOT NULL CHECK (feature_name IN ('inline_blame_popover', 'file_tree_browser_popover')),
    dismissed_at timestamptz NOT NULL DEFAULT current_timestamp,
    PRIMARY KEY (username, feature_name)
);
