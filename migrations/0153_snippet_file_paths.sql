ALTER TABLE personal_snippets
    ALTER COLUMN file_path TYPE text[] USING ARRAY[file_path];
ALTER TABLE personal_snippets RENAME COLUMN file_path TO file_paths;
ALTER TABLE personal_snippets
    ADD CONSTRAINT personal_snippets_file_count CHECK (cardinality(file_paths) BETWEEN 1 AND 10);
