CREATE TABLE gitlab_review_external_diffs (
    version_id bigint PRIMARY KEY REFERENCES review_diff_versions(id) ON DELETE CASCADE,
    fingerprint bytea NOT NULL CHECK (octet_length(fingerprint)=32),
    sha256 bytea NOT NULL CHECK (octet_length(sha256)=32),
    blob bytea NOT NULL,
    metadata jsonb NOT NULL
);
