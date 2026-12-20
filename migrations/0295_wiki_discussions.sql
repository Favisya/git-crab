-- CE uses the same Note global ID for issue and wiki notes.
CREATE TABLE wiki_notes (
    id bigint PRIMARY KEY DEFAULT nextval('issue_notes_id_seq'),
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    page_id bigint NOT NULL,
    discussion_id uuid NOT NULL,
    author text NOT NULL REFERENCES accounts(username) ON UPDATE CASCADE,
    body text NOT NULL,
    internal boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    resolved_by text REFERENCES accounts(username) ON UPDATE CASCADE ON DELETE SET NULL,
    resolved_at timestamptz
);
CREATE INDEX wiki_notes_by_page ON wiki_notes(page_id,id);
CREATE INDEX wiki_notes_by_discussion ON wiki_notes(discussion_id);

CREATE TABLE wiki_awards (
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    page_id bigint NOT NULL,
    note_id bigint REFERENCES wiki_notes(id) ON DELETE CASCADE,
    username text NOT NULL REFERENCES accounts(username) ON UPDATE CASCADE ON DELETE CASCADE,
    name text NOT NULL
);
CREATE UNIQUE INDEX wiki_awards_per_user ON wiki_awards(page_id,coalesce(note_id,0),username,name);
