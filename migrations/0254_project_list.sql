-- Historical rows have only their activity timestamp. Record settings edits
-- separately from now on so project lists can sort by either column.
ALTER TABLE projects ADD COLUMN updated_at timestamptz;
UPDATE projects SET updated_at=last_activity_at;
ALTER TABLE projects ALTER COLUMN updated_at SET NOT NULL,
    ALTER COLUMN updated_at SET DEFAULT now();

CREATE FUNCTION forge_project_updated_at() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.updated_at := statement_timestamp();
    RETURN NEW;
END $$;
CREATE TRIGGER project_updated_at BEFORE UPDATE ON projects
    FOR EACH ROW WHEN (OLD.* IS DISTINCT FROM NEW.*)
    EXECUTE FUNCTION forge_project_updated_at();

-- GitLab ranks search hits by the Jaccard similarity of padded word trigrams.
-- A schema-only restore role cannot install extensions at database scope.
CREATE FUNCTION forge_project_similarity(value text, term text) RETURNS real
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    WITH grams AS (
        SELECT DISTINCT side, substr('  ' || word || ' ', n, 3) AS gram
        FROM (VALUES (1, value), (2, term)) AS input(side, words)
        CROSS JOIN LATERAL regexp_split_to_table(lower(words),'[^[:alnum:]]+') AS word
        CROSS JOIN LATERAL generate_series(1, char_length(word) + 1) AS n
        WHERE word <> ''
    )
    SELECT coalesce(count(*) FILTER (WHERE occurrences=2)::real / nullif(count(*),0), 0)
    FROM (SELECT count(*) AS occurrences FROM grams GROUP BY gram) AS matches
$$;
