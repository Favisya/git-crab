CREATE TABLE accounts (
    username text PRIMARY KEY,
    token_digest bytea NOT NULL
);
CREATE TABLE projects (
    id uuid PRIMARY KEY,
    owner text NOT NULL REFERENCES accounts(username),
    name text NOT NULL,
    ready boolean NOT NULL DEFAULT false,
    UNIQUE (owner, name)
);
CREATE TABLE members (
    project_id uuid NOT NULL REFERENCES projects(id),
    username text NOT NULL REFERENCES accounts(username),
    role text NOT NULL CHECK (role IN ('reader', 'writer')),
    PRIMARY KEY (project_id, username)
);
