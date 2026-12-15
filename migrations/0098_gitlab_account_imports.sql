CREATE TABLE gitlab_account_imports (
    source_instance text NOT NULL,
    source_user bigint NOT NULL CHECK (source_user > 0),
    username text NOT NULL REFERENCES accounts(username),
    PRIMARY KEY (source_instance, source_user),
    UNIQUE (source_instance, username)
);
