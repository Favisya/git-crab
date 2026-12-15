-- GitLab derives draft status from the title. Existing requests are classified on read.
CREATE FUNCTION forge_ready_title(original text) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT regexp_replace(original COLLATE "C", '^((\[draft\]|\(draft\)|draft:)[[:space:]]*)+', '', 'i')
$$;
