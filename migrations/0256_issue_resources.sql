CREATE TABLE issue_zoom_meetings (
    issue_id bigint PRIMARY KEY REFERENCES issues(id) ON DELETE CASCADE,
    url text NOT NULL CHECK (length(url) BETWEEN 1 AND 255)
);

CREATE TABLE issue_email_participants (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    issue_id bigint NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    email text NOT NULL CHECK (length(email) BETWEEN 3 AND 254)
);

CREATE UNIQUE INDEX issue_email_participants_address
    ON issue_email_participants(issue_id, lower(email));
