CREATE TABLE account_notification_settings (
    username text PRIMARY KEY REFERENCES accounts(username) ON DELETE CASCADE,
    level text NOT NULL CHECK (level IN ('global', 'watch', 'participating', 'mention', 'disabled', 'custom')),
    events jsonb NOT NULL CHECK (jsonb_typeof(events) = 'object')
);
