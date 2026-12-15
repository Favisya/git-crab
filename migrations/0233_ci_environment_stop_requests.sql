CREATE TABLE ci_environment_stop_requests (
    environment_id bigint PRIMARY KEY REFERENCES ci_environments(id) ON DELETE CASCADE
);
