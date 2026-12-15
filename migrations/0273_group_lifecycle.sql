ALTER TABLE namespaces
    ADD COLUMN description text,
    ADD COLUMN deletion_marked_at timestamptz,
    ADD COLUMN deletion_marked_by text REFERENCES accounts(username) ON DELETE SET NULL,
    ADD COLUMN deletion_original_path text,
    ADD COLUMN deletion_original_name text,
    ADD COLUMN purge_requested boolean NOT NULL DEFAULT false,
    ADD CHECK (num_nonnulls(deletion_marked_at,deletion_original_path,deletion_original_name) IN (0,3)),
    ADD CHECK (deletion_marked_at IS NOT NULL OR NOT purge_requested);
CREATE INDEX group_deletions_due ON namespaces(deletion_marked_at) WHERE deletion_marked_at IS NOT NULL;

CREATE FUNCTION forge_group_pending_deletion(group_id bigint) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS(
        SELECT FROM namespaces n JOIN namespaces ancestor ON ancestor.id=ANY(n.traversal_ids)
        WHERE n.id=group_id AND ancestor.deletion_marked_at IS NOT NULL
    )
$$;

-- Recheck permissions in the worker. A deleted destination must never turn a
-- request to move into a group into a request to create a top-level namespace.
CREATE TABLE group_transfer_requests (
    namespace_id bigint PRIMARY KEY REFERENCES namespaces(id) ON DELETE CASCADE,
    requested_by text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    new_parent_id bigint,
    requested_at timestamptz NOT NULL DEFAULT now()
);

-- Keep a project's namespace id and repository stable across ancestor renames.
-- The project route trigger creates the same redirects as project transfers.
ALTER TABLE projects DROP CONSTRAINT projects_owner_fkey,
    ADD CONSTRAINT projects_owner_fkey FOREIGN KEY(owner) REFERENCES namespaces(full_path) ON UPDATE CASCADE;
CREATE FUNCTION forge_move_group_route() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE namespace_routes SET full_path=NEW.full_path WHERE namespace_id=NEW.id;
    RETURN NEW;
END $$;
CREATE TRIGGER move_group_route AFTER UPDATE OF full_path ON namespaces FOR EACH ROW
WHEN (OLD.full_path IS DISTINCT FROM NEW.full_path) EXECUTE FUNCTION forge_move_group_route();

-- A newly claimed namespace must not route a Git client to projects left by
-- the previous owner. Match a whole path segment, including literal underscores.
CREATE OR REPLACE FUNCTION forge_claim_project_path() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM project_redirects WHERE full_path=NEW.full_path;
    IF NEW.namespace_id IS NOT NULL THEN
        DELETE FROM project_redirects WHERE starts_with(full_path,NEW.full_path||'/');
    END IF;
    RETURN NEW;
END $$;
