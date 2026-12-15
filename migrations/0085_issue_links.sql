CREATE TABLE issue_links (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    source_id bigint NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    target_id bigint NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (source_id <> target_id)
);
CREATE UNIQUE INDEX issue_links_pair ON issue_links (least(source_id,target_id), greatest(source_id,target_id));
CREATE INDEX issue_links_source ON issue_links(source_id);
CREATE INDEX issue_links_target ON issue_links(target_id);
