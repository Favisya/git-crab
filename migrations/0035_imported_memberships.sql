CREATE TABLE gitlab_group_nodes (
    root_namespace_id bigint NOT NULL REFERENCES gitlab_group_imports(namespace_id) ON DELETE CASCADE,
    source_group bigint NOT NULL CHECK (source_group>0),
    namespace_id bigint NOT NULL UNIQUE REFERENCES namespaces(id) ON DELETE CASCADE,
    PRIMARY KEY(root_namespace_id,source_group)
);
CREATE TABLE gitlab_member_imports (
    namespace_id bigint REFERENCES namespaces(id) ON DELETE CASCADE,
    project_id uuid REFERENCES projects(id) ON DELETE CASCADE,
    source_container bigint NOT NULL CHECK (source_container>0),
    source_member bigint NOT NULL CHECK (source_member>0),
    source_user bigint NOT NULL CHECK (source_user>0),
    username text NOT NULL REFERENCES accounts(username),
    access_level integer NOT NULL CHECK (access_level IN (20,30,40,50)),
    CHECK (num_nonnulls(namespace_id,project_id)=1),
    UNIQUE NULLS NOT DISTINCT(namespace_id,project_id,source_member),
    UNIQUE NULLS NOT DISTINCT(namespace_id,project_id,username)
);
