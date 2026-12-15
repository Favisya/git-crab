CREATE TABLE gitlab_group_imports (
    namespace_id bigint PRIMARY KEY REFERENCES namespaces(id) ON DELETE CASCADE,
    source_root bigint NOT NULL CHECK (source_root > 0),
    fingerprint bytea NOT NULL CHECK (octet_length(fingerprint)=32)
);
