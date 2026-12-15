CREATE TABLE project_redirects (
    full_path text PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE
);
CREATE INDEX project_redirects_project ON project_redirects(project_id);
CREATE FUNCTION forge_claim_project_path() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM project_redirects WHERE full_path=NEW.full_path;
    RETURN NEW;
END $$;
CREATE TRIGGER claim_project_path AFTER INSERT OR UPDATE OF full_path ON namespace_routes
FOR EACH ROW EXECUTE FUNCTION forge_claim_project_path();
CREATE FUNCTION forge_move_project_route() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF (OLD.owner,OLD.name) IS DISTINCT FROM (NEW.owner,NEW.name) THEN
        UPDATE namespace_routes SET full_path=NEW.owner||'/'||NEW.name WHERE project_id=NEW.id;
        INSERT INTO project_redirects(full_path,project_id) VALUES(OLD.owner||'/'||OLD.name,NEW.id)
        ON CONFLICT(full_path) DO UPDATE SET project_id=EXCLUDED.project_id;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER move_project_route AFTER UPDATE OF owner,name ON projects FOR EACH ROW EXECUTE FUNCTION forge_move_project_route();
CREATE FUNCTION forge_project_for_route(owner_path text,project_slug text) RETURNS uuid
LANGUAGE sql STABLE AS $$
    SELECT project_id FROM namespace_routes WHERE full_path=owner_path||'/'||project_slug
    UNION ALL
    SELECT project_id FROM project_redirects WHERE full_path=owner_path||'/'||project_slug
        AND NOT EXISTS(SELECT FROM namespace_routes WHERE full_path=owner_path||'/'||project_slug)
$$;
