-- GitLab CE records older project links without a repository type.
COPY (
    SELECT DISTINCT object.oid, object.size
    FROM lfs_objects AS object
    JOIN lfs_objects_projects AS link ON link.lfs_object_id = object.id
    WHERE link.project_id = :'project_id'::bigint
      AND (link.repository_type = 0 OR link.repository_type IS NULL)
    ORDER BY object.oid
) TO STDOUT;
