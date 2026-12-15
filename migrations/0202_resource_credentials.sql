ALTER TABLE accounts ADD COLUMN resource_bot boolean NOT NULL DEFAULT false;

CREATE TABLE resource_token_bots (
    username text PRIMARY KEY REFERENCES accounts(username) ON UPDATE CASCADE ON DELETE CASCADE,
    project_id uuid REFERENCES projects(id) ON DELETE CASCADE,
    namespace_id bigint REFERENCES namespaces(id) ON DELETE CASCADE,
    access_level integer NOT NULL CHECK (access_level IN (10,15,20,30,40,50)),
    CHECK (num_nonnulls(project_id,namespace_id)=1)
);
CREATE INDEX resource_token_bots_project ON resource_token_bots(project_id);
CREATE INDEX resource_token_bots_group ON resource_token_bots(namespace_id);

CREATE TABLE deploy_tokens (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid REFERENCES projects(id) ON DELETE CASCADE,
    namespace_id bigint REFERENCES namespaces(id) ON DELETE CASCADE,
    name text NOT NULL,
    username text,
    digest bytea NOT NULL UNIQUE,
    scopes text[] NOT NULL CHECK (cardinality(scopes)>0),
    expires_at timestamptz,
    revoked boolean NOT NULL DEFAULT false,
    CHECK (num_nonnulls(project_id,namespace_id)=1)
);
CREATE INDEX deploy_tokens_project ON deploy_tokens(project_id);
CREATE INDEX deploy_tokens_group ON deploy_tokens(namespace_id);

CREATE OR REPLACE FUNCTION forge_personal_namespace() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NOT NEW.resource_bot THEN
        INSERT INTO namespaces(kind,path,name,personal_owner) VALUES('user',NEW.username,NEW.username,NEW.username);
    END IF;
    RETURN NEW;
END $$;

CREATE FUNCTION forge_resource_bot_grant() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NOT EXISTS(SELECT FROM accounts WHERE username=NEW.username AND resource_bot) THEN
        RETURN NEW;
    END IF;
    IF TG_TABLE_NAME='members' THEN
        IF EXISTS(SELECT FROM resource_token_bots WHERE username=NEW.username AND project_id=NEW.project_id) THEN
            RETURN NEW;
        END IF;
    ELSE
        IF EXISTS(SELECT FROM resource_token_bots WHERE username=NEW.username AND namespace_id=NEW.namespace_id) THEN
            RETURN NEW;
        END IF;
    END IF;
    RAISE check_violation USING MESSAGE='Resource bot membership is outside its namespace';
END $$;
CREATE TRIGGER resource_bot_project_grant BEFORE INSERT OR UPDATE OF username, project_id ON members
    FOR EACH ROW EXECUTE FUNCTION forge_resource_bot_grant();
CREATE TRIGGER resource_bot_group_grant BEFORE INSERT OR UPDATE OF username, namespace_id ON group_members
    FOR EACH ROW EXECUTE FUNCTION forge_resource_bot_grant();

ALTER TABLE generic_packages ALTER COLUMN creator DROP NOT NULL;
