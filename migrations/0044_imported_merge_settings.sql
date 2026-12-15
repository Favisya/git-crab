CREATE TABLE gitlab_project_merge_settings (
    project_id uuid PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    source_project bigint NOT NULL CHECK(source_project>0),
    squash_option text CHECK(squash_option IN ('always','never','default_on','default_off')),
    require_resolved_discussions boolean,
    CHECK(squash_option IS NOT NULL OR require_resolved_discussions IS NOT NULL)
);
