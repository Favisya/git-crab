CREATE TABLE gitlab_ssh_key_imports (
    source_instance text NOT NULL,
    source_key bigint NOT NULL CHECK (source_key > 0),
    source_user bigint NOT NULL,
    fingerprint text NOT NULL,
    key_id uuid UNIQUE REFERENCES ssh_keys(id) ON DELETE SET NULL,
    PRIMARY KEY (source_instance, source_key),
    FOREIGN KEY (source_instance, source_user) REFERENCES gitlab_account_imports(source_instance, source_user)
);
