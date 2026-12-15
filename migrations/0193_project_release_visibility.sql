ALTER TABLE projects ADD COLUMN releases_access_level text NOT NULL DEFAULT 'enabled'
    CHECK (releases_access_level IN ('disabled', 'private', 'enabled'));
