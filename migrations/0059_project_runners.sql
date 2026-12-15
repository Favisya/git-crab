CREATE TABLE ci_project_runners (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    creator text NOT NULL REFERENCES accounts(username),
    uuid uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    token_digest bytea NOT NULL UNIQUE,
    description text NOT NULL,
    tags text[] NOT NULL DEFAULT '{}',
    paused boolean NOT NULL DEFAULT false,
    run_untagged boolean NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ci_runners_project ON ci_project_runners(project_id,id);
CREATE TABLE ci_runner_managers (
    runner_id bigint NOT NULL REFERENCES ci_project_runners(id) ON DELETE CASCADE,
    system_id text NOT NULL,
    first_seen_at timestamptz NOT NULL DEFAULT now(),
    contacted_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(runner_id,system_id)
);
