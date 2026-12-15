ALTER TABLE namespaces DROP CONSTRAINT namespaces_path_check;
ALTER TABLE namespaces ADD CONSTRAINT namespaces_path_check CHECK (
    (kind='user' AND path ~ '^[a-z][a-z0-9_-]{0,63}$') OR
    (kind='group' AND path ~ '^[a-z0-9_][a-z0-9_.-]{0,63}$'
     AND path !~ '(\.|\.git|\.atom)$' AND (parent_id IS NOT NULL OR path !~ '^[0-9]+$'))
);
