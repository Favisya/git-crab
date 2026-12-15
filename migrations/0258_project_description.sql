-- Repository creation, import and fork code use a non-null description.
-- Preserve the distinction between an explicit REST null and an empty string
-- without changing the existing project views or the meaning of older rows.
ALTER TABLE projects ADD COLUMN description_is_null boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT project_description_null_check CHECK (NOT description_is_null OR description='');
