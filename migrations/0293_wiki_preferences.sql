ALTER TABLE work_item_user_preferences
    ADD COLUMN wiki_use_auto_commit_message boolean NOT NULL DEFAULT false;

CREATE TABLE wiki_page_subscriptions (
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    page_id bigint NOT NULL,
    username text NOT NULL REFERENCES accounts(username) ON UPDATE CASCADE ON DELETE CASCADE,
    PRIMARY KEY (project_id, page_id, username)
);
