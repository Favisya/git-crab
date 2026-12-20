-- A snoozed item remains pending and reappears automatically at this instant.
ALTER TABLE personal_todos ADD COLUMN snoozed_until timestamptz;
