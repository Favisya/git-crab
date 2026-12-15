ALTER TABLE namespaces ADD COLUMN project_creation_level text NOT NULL DEFAULT 'maintainer'
    CHECK (project_creation_level IN ('noone','owner','maintainer','developer'));
ALTER TABLE namespaces ADD COLUMN subgroup_creation_level text NOT NULL DEFAULT 'owner'
    CHECK (subgroup_creation_level IN ('owner','maintainer'));
