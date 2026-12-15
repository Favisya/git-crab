ALTER TABLE gitlab_upload_imports
    ADD COLUMN source_upload_id bigint CHECK (source_upload_id > 0),
    ADD COLUMN source_metadata_sha256 bytea CHECK (octet_length(source_metadata_sha256) = 32),
    ADD CHECK ((source_upload_id IS NULL) = (source_metadata_sha256 IS NULL));

CREATE UNIQUE INDEX gitlab_upload_imports_source_id
    ON gitlab_upload_imports(project_id,source_upload_id) WHERE source_upload_id IS NOT NULL;

CREATE UNIQUE INDEX gitlab_upload_imports_identified_target
    ON gitlab_upload_imports(upload_id) WHERE source_upload_id IS NOT NULL AND upload_id IS NOT NULL;
