-- Keep the original author and leave the editor unknown for historical notes.
ALTER TABLE issue_notes
    ADD COLUMN last_edited_by_id bigint REFERENCES accounts(api_id) ON DELETE SET NULL;
