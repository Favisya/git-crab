-- The note body is covered by the existing review import fingerprint.
-- A separate receipt lets older imports acquire source thread membership.
ALTER TABLE gitlab_review_note_imports ADD COLUMN thread_fingerprint bytea;
