ALTER TABLE namespaces ADD COLUMN visibility text NOT NULL DEFAULT 'private'
    CHECK (visibility IN ('private', 'public'));
CREATE INDEX namespaces_public_groups ON namespaces(full_path, id) WHERE visibility='public' AND kind='group';
