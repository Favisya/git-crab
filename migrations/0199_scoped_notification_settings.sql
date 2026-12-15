CREATE TABLE account_scoped_notification_settings (
    username TEXT NOT NULL REFERENCES accounts(username) ON DELETE CASCADE ON UPDATE CASCADE,
    namespace_id BIGINT REFERENCES namespaces(id) ON DELETE CASCADE,
    project_id UUID REFERENCES projects(id) ON DELETE CASCADE,
    level TEXT NOT NULL DEFAULT 'global' CHECK (level IN ('global','watch','participating','mention','disabled','custom')),
    events JSONB NOT NULL DEFAULT '{}',
    notification_email TEXT,
    CHECK (num_nonnulls(namespace_id,project_id) = 1),
    UNIQUE NULLS NOT DISTINCT (username,namespace_id,project_id)
);
