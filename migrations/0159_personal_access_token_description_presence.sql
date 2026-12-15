-- Older writers store an empty string for both omitted and explicit descriptions.
-- Preserve those rows and keep the original text column readable by older code.
ALTER TABLE personal_access_tokens
    ADD COLUMN description_provided boolean NOT NULL DEFAULT true;
