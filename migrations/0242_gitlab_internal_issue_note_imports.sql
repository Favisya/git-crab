ALTER TABLE gitlab_issue_note_imports ADD COLUMN internal_fingerprint bytea
    CHECK (octet_length(internal_fingerprint)=32);
