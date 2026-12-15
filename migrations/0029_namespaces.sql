CREATE TABLE namespaces (
    id bigint PRIMARY KEY GENERATED ALWAYS AS IDENTITY,
    kind text NOT NULL CHECK (kind IN ('user','group')),
    path text NOT NULL CHECK (path ~ '^[a-z][a-z0-9_-]{0,63}$'),
    name text NOT NULL,
    parent_id bigint REFERENCES namespaces(id),
    personal_owner text UNIQUE REFERENCES accounts(username),
    full_path text NOT NULL UNIQUE,
    traversal_ids bigint[] NOT NULL CHECK (cardinality(traversal_ids) BETWEEN 1 AND 20),
    CHECK ((kind='user')=(personal_owner IS NOT NULL)),
    CHECK (kind<>'user' OR (parent_id IS NULL AND path=personal_owner))
);
CREATE INDEX namespaces_parent ON namespaces(parent_id);
CREATE INDEX namespaces_tree ON namespaces USING gin(traversal_ids);
CREATE FUNCTION forge_namespace_path() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE parent namespaces%ROWTYPE;
BEGIN
    IF NEW.parent_id IS NULL THEN
        NEW.full_path := NEW.path;
        NEW.traversal_ids := ARRAY[NEW.id];
    ELSE
        SELECT * INTO STRICT parent FROM namespaces WHERE id=NEW.parent_id AND kind='group';
        NEW.full_path := parent.full_path || '/' || NEW.path;
        NEW.traversal_ids := parent.traversal_ids || NEW.id;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER namespace_path BEFORE INSERT ON namespaces FOR EACH ROW EXECUTE FUNCTION forge_namespace_path();
CREATE FUNCTION forge_personal_namespace() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO namespaces(kind,path,name,personal_owner) VALUES('user',NEW.username,NEW.username,NEW.username);
    RETURN NEW;
END $$;
CREATE TRIGGER personal_namespace AFTER INSERT ON accounts FOR EACH ROW EXECUTE FUNCTION forge_personal_namespace();
INSERT INTO namespaces(kind,path,name,personal_owner) SELECT 'user',username,username,username FROM accounts ORDER BY api_id;

ALTER TABLE projects DROP CONSTRAINT projects_owner_fkey;
ALTER TABLE projects ADD COLUMN namespace_id bigint REFERENCES namespaces(id);
UPDATE projects p SET namespace_id=n.id FROM namespaces n WHERE n.full_path=p.owner;
ALTER TABLE projects ALTER COLUMN namespace_id SET NOT NULL;
ALTER TABLE projects ADD FOREIGN KEY(owner) REFERENCES namespaces(full_path);
CREATE INDEX projects_namespace ON projects(namespace_id);
CREATE FUNCTION forge_project_namespace() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    SELECT id INTO STRICT NEW.namespace_id FROM namespaces WHERE full_path=NEW.owner;
    RETURN NEW;
END $$;
CREATE TRIGGER project_namespace BEFORE INSERT OR UPDATE OF owner ON projects FOR EACH ROW EXECUTE FUNCTION forge_project_namespace();

-- Reserve one canonical path across both tables, including unpublished projects.
CREATE TABLE namespace_routes (
    full_path text PRIMARY KEY,
    namespace_id bigint UNIQUE REFERENCES namespaces(id) ON DELETE CASCADE,
    project_id uuid UNIQUE REFERENCES projects(id) ON DELETE CASCADE,
    CHECK (num_nonnulls(namespace_id,project_id)=1)
);
INSERT INTO namespace_routes(full_path,namespace_id) SELECT full_path,id FROM namespaces;
INSERT INTO namespace_routes(full_path,project_id) SELECT owner||'/'||name,id FROM projects;
CREATE FUNCTION forge_reserve_route() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME='namespaces' THEN
        INSERT INTO namespace_routes(full_path,namespace_id) VALUES(NEW.full_path,NEW.id);
    ELSE
        INSERT INTO namespace_routes(full_path,project_id) VALUES(NEW.owner||'/'||NEW.name,NEW.id);
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER namespace_route AFTER INSERT ON namespaces FOR EACH ROW EXECUTE FUNCTION forge_reserve_route();
CREATE TRIGGER project_route AFTER INSERT ON projects FOR EACH ROW EXECUTE FUNCTION forge_reserve_route();
