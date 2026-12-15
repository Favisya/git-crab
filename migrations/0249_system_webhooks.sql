CREATE TABLE system_webhooks (
    id bigint PRIMARY KEY GENERATED ALWAYS AS IDENTITY,
    url text NOT NULL,
    name text,
    description text,
    encrypted_token bytea,
    encrypted_signing_token bytea,
    push_events boolean NOT NULL DEFAULT false,
    tag_push_events boolean NOT NULL DEFAULT false,
    merge_requests_events boolean NOT NULL DEFAULT false,
    repository_update_events boolean NOT NULL DEFAULT true,
    enable_ssl_verification boolean NOT NULL DEFAULT true,
    push_events_branch_filter text,
    branch_filter_strategy text NOT NULL DEFAULT 'wildcard'
        CHECK (branch_filter_strategy IN ('all_branches','wildcard','regex')),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

CREATE TABLE system_webhook_deliveries (
    id bigint PRIMARY KEY GENERATED ALWAYS AS IDENTITY,
    hook_id bigint NOT NULL REFERENCES system_webhooks(id) ON DELETE CASCADE,
    event_id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    event_type text NOT NULL DEFAULT 'lifecycle'
        CHECK (event_type IN ('lifecycle','push','tag_push','merge_request','repository_update')),
    payload jsonb NOT NULL,
    available_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    attempts smallint NOT NULL DEFAULT 0
);
CREATE INDEX system_webhook_delivery_hook ON system_webhook_deliveries(hook_id,id);

CREATE TABLE system_webhook_events (
    id bigint PRIMARY KEY GENERATED ALWAYS AS IDENTITY,
    hook_id bigint NOT NULL REFERENCES system_webhooks(id) ON DELETE CASCADE,
    event_id uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    request_headers jsonb NOT NULL,
    request_data jsonb NOT NULL,
    response_status text NOT NULL,
    response_body text NOT NULL,
    response_headers jsonb NOT NULL,
    execution_duration double precision NOT NULL,
    url text NOT NULL
);
CREATE INDEX system_webhook_events_hook ON system_webhook_events(hook_id,id DESC);
CREATE INDEX system_webhook_events_age ON system_webhook_events(created_at,id);

CREATE TABLE system_webhook_rate_limits (
    actor text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    operation text NOT NULL CHECK (operation IN ('create','resend')),
    window_started timestamptz NOT NULL DEFAULT statement_timestamp(),
    count integer NOT NULL DEFAULT 1,
    PRIMARY KEY (actor,operation)
);

-- Lifecycle events are snapshotted at mutation time, before the actor, path or role changes again.
ALTER TABLE accounts ADD COLUMN created_at timestamptz NOT NULL DEFAULT statement_timestamp();
ALTER TABLE members ADD COLUMN created_at timestamptz NOT NULL DEFAULT statement_timestamp();
ALTER TABLE group_members ADD COLUMN created_at timestamptz NOT NULL DEFAULT statement_timestamp();

CREATE FUNCTION forge_system_hook_time(value timestamptz) RETURNS text
LANGUAGE sql STABLE STRICT AS $$
    SELECT to_char(value AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"');
$$;

CREATE FUNCTION forge_enqueue_system_lifecycle(payload jsonb) RETURNS void
LANGUAGE sql AS $$
    INSERT INTO system_webhook_deliveries(hook_id,payload)
    SELECT id,payload FROM system_webhooks ORDER BY id FOR SHARE;
$$;

CREATE FUNCTION forge_enqueue_system_project_snapshot(item projects, kind text, previous_path text DEFAULT NULL)
RETURNS void LANGUAGE plpgsql AS $$
DECLARE scope namespaces%ROWTYPE;
DECLARE payload jsonb;
DECLARE owner_name text;
DECLARE owner_email text;
DECLARE owners jsonb;
BEGIN
    IF NOT item.ready OR NOT EXISTS(SELECT FROM system_webhooks) THEN RETURN; END IF;
    SELECT * INTO scope FROM namespaces WHERE id=item.namespace_id;
    IF scope.kind='user' THEN
        SELECT coalesce(display_name,username),coalesce(nullif(public_email,''),'[REDACTED]')
        INTO owner_name,owner_email FROM accounts WHERE username=scope.personal_owner;
    ELSE
        owner_name := scope.name;
        owner_email := '';
    END IF;
    SELECT coalesce(jsonb_agg(jsonb_build_object('name',coalesce(a.display_name,a.username),
        'email',coalesce(nullif(a.public_email,''),'[REDACTED]')) ORDER BY a.api_id),'[]'::jsonb)
    INTO owners FROM namespace_membership m JOIN accounts a ON a.username=m.actor
    WHERE m.namespace_id=item.namespace_id AND m.access_level=50;
    payload := jsonb_build_object('event_name',kind,'name',coalesce(item.display_name,item.name),
        'path',item.name,'path_with_namespace',item.owner||'/'||item.name,'project_id',item.api_id,
        'project_namespace_id',item.namespace_id,'owner_name',owner_name,'owner_email',owner_email,
        'owners',owners,'project_visibility',item.visibility,'created_at',forge_system_hook_time(item.created_at),
        'updated_at',forge_system_hook_time(statement_timestamp()));
    IF previous_path IS NOT NULL THEN
        payload := payload||jsonb_build_object('old_path_with_namespace',previous_path);
    END IF;
    PERFORM forge_enqueue_system_lifecycle(payload);
END $$;

CREATE FUNCTION forge_system_project_lifecycle() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='DELETE' THEN
        PERFORM forge_enqueue_system_project_snapshot(OLD,'project_destroy');
    ELSIF TG_OP='INSERT' OR NOT OLD.ready THEN
        PERFORM forge_enqueue_system_project_snapshot(NEW,'project_create');
    ELSIF NEW.namespace_id IS DISTINCT FROM OLD.namespace_id THEN
        PERFORM forge_enqueue_system_project_snapshot(NEW,'project_transfer',OLD.owner||'/'||OLD.name);
    ELSIF NEW.archived IS DISTINCT FROM OLD.archived THEN
        PERFORM forge_enqueue_system_project_snapshot(NEW,'project_update');
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER system_hook_project_lifecycle
    AFTER INSERT OR UPDATE OF ready,owner,namespace_id,archived
    OR DELETE ON projects FOR EACH ROW EXECUTE FUNCTION forge_system_project_lifecycle();

CREATE FUNCTION forge_system_group_lifecycle() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE item namespaces%ROWTYPE;
DECLARE kind text;
DECLARE payload jsonb;
BEGIN
    IF NOT EXISTS(SELECT FROM system_webhooks) THEN RETURN NULL; END IF;
    IF TG_OP='DELETE' THEN
        item := OLD;
        kind := 'group_destroy';
    ELSE
        item := NEW;
        IF TG_OP='INSERT' THEN
            kind := 'group_create';
        ELSIF NEW.path IS DISTINCT FROM OLD.path THEN
            kind := 'group_rename';
        ELSE
            RETURN NULL;
        END IF;
    END IF;
    IF item.kind<>'group' THEN RETURN NULL; END IF;
    payload := jsonb_build_object('event_name',kind,'name',item.name,'path',item.path,'full_path',item.full_path,
        'group_id',item.id,'created_at',forge_system_hook_time(item.created_at),
        'updated_at',forge_system_hook_time(item.updated_at));
    IF kind='group_rename' THEN
        payload := payload||jsonb_build_object('old_path',OLD.path,'old_full_path',OLD.full_path);
    END IF;
    PERFORM forge_enqueue_system_lifecycle(payload);
    RETURN NULL;
END $$;
CREATE TRIGGER system_hook_group_lifecycle AFTER INSERT OR UPDATE OF path OR DELETE ON namespaces
    FOR EACH ROW EXECUTE FUNCTION forge_system_group_lifecycle();

CREATE FUNCTION forge_system_user_lifecycle() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE item accounts%ROWTYPE;
DECLARE kind text;
DECLARE payload jsonb;
BEGIN
    IF NOT EXISTS(SELECT FROM system_webhooks) THEN RETURN NULL; END IF;
    IF TG_OP='DELETE' THEN
        item := OLD;
        kind := 'user_destroy';
    ELSE
        item := NEW;
        IF TG_OP='INSERT' THEN
            kind := 'user_create';
        ELSIF NEW.username IS DISTINCT FROM OLD.username THEN
            kind := 'user_rename';
        ELSE
            RETURN NULL;
        END IF;
    END IF;
    IF item.resource_bot THEN RETURN NULL; END IF;
    payload := jsonb_build_object('event_name',kind,'name',coalesce(item.display_name,item.username),
        'username',item.username,'user_id',item.api_id,'email',item.primary_email,
        'created_at',forge_system_hook_time(item.created_at),'updated_at',forge_system_hook_time(statement_timestamp()));
    IF kind='user_rename' THEN payload := payload||jsonb_build_object('old_username',OLD.username); END IF;
    PERFORM forge_enqueue_system_lifecycle(payload);
    RETURN NULL;
END $$;
CREATE TRIGGER system_hook_user_lifecycle AFTER INSERT OR UPDATE OF username OR DELETE ON accounts
    FOR EACH ROW EXECUTE FUNCTION forge_system_user_lifecycle();

CREATE FUNCTION forge_system_hook_access_name(level integer) RETURNS text LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT CASE level WHEN 10 THEN 'Guest' WHEN 15 THEN 'Planner' WHEN 20 THEN 'Reporter' WHEN 30 THEN 'Developer'
        WHEN 40 THEN 'Maintainer' WHEN 50 THEN 'Owner' END;
$$;

CREATE FUNCTION forge_system_membership_lifecycle() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE item record;
DECLARE actor accounts%ROWTYPE;
DECLARE p projects%ROWTYPE;
DECLARE g namespaces%ROWTYPE;
DECLARE kind text;
DECLARE payload jsonb;
BEGIN
    IF NOT EXISTS(SELECT FROM system_webhooks) THEN RETURN NULL; END IF;
    IF TG_OP='DELETE' THEN item := OLD; ELSE item := NEW; END IF;
    SELECT * INTO actor FROM accounts WHERE username=item.username;
    IF NOT FOUND OR actor.resource_bot THEN RETURN NULL; END IF;
    IF TG_TABLE_NAME='group_members' THEN
        SELECT * INTO g FROM namespaces WHERE id=item.namespace_id;
        IF NOT FOUND THEN RETURN NULL; END IF;
        IF TG_OP='UPDATE' AND (OLD.access_level,OLD.expires_at) IS NOT DISTINCT FROM (NEW.access_level,NEW.expires_at) THEN
            RETURN NULL;
        END IF;
        kind := CASE TG_OP WHEN 'INSERT' THEN 'user_add_to_group' WHEN 'UPDATE' THEN 'user_update_for_group' ELSE 'user_remove_from_group' END;
        payload := jsonb_build_object('group_name',g.name,'group_path',g.path,'group_id',g.id,
            'group_access',forge_system_hook_access_name(item.access_level),'expires_at',item.expires_at);
    ELSE
        SELECT * INTO p FROM projects WHERE id=item.project_id AND ready;
        IF NOT FOUND THEN RETURN NULL; END IF;
        IF TG_OP='UPDATE' AND (OLD.role,OLD.expires_at) IS NOT DISTINCT FROM (NEW.role,NEW.expires_at) THEN
            RETURN NULL;
        END IF;
        kind := CASE TG_OP WHEN 'INSERT' THEN 'user_add_to_team' WHEN 'UPDATE' THEN 'user_update_for_team' ELSE 'user_remove_from_team' END;
        payload := jsonb_build_object('project_name',coalesce(p.display_name,p.name),'project_path',p.name,
            'project_path_with_namespace',p.owner||'/'||p.name,'project_id',p.api_id,'project_visibility',p.visibility,
            'access_level',forge_system_hook_access_name(forge_project_member_level(item.role)));
    END IF;
    PERFORM forge_enqueue_system_lifecycle(payload||jsonb_build_object('event_name',kind,
        'user_username',actor.username,'user_name',coalesce(actor.display_name,actor.username),
        'user_email',coalesce(nullif(actor.public_email,''),'[REDACTED]'),'user_id',actor.api_id,
        'created_at',forge_system_hook_time(item.created_at),'updated_at',forge_system_hook_time(statement_timestamp())));
    RETURN NULL;
END $$;
CREATE TRIGGER system_hook_group_membership AFTER INSERT OR UPDATE OF access_level,expires_at OR DELETE ON group_members
    FOR EACH ROW EXECUTE FUNCTION forge_system_membership_lifecycle();
CREATE TRIGGER system_hook_project_membership AFTER INSERT OR UPDATE OF role,expires_at OR DELETE ON members
    FOR EACH ROW EXECUTE FUNCTION forge_system_membership_lifecycle();

CREATE FUNCTION forge_system_key_lifecycle() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE item ssh_keys%ROWTYPE;
DECLARE kind text;
BEGIN
    IF NOT EXISTS(SELECT FROM system_webhooks) THEN RETURN NULL; END IF;
    IF TG_OP='DELETE' THEN item := OLD; kind := 'key_destroy'; ELSE item := NEW; kind := 'key_create'; END IF;
    IF item.deploy OR item.public_key IS NULL THEN RETURN NULL; END IF;
    PERFORM forge_enqueue_system_lifecycle(jsonb_build_object('event_name',kind,'key',item.public_key,
        'id',item.api_id,'username',item.username,'created_at',forge_system_hook_time(item.created_at),
        'updated_at',forge_system_hook_time(item.created_at)));
    RETURN NULL;
END $$;
CREATE TRIGGER system_hook_key_lifecycle AFTER INSERT OR DELETE ON ssh_keys
    FOR EACH ROW EXECUTE FUNCTION forge_system_key_lifecycle();
