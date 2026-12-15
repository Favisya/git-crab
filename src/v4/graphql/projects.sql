-- Count before applying cursor boundaries. The left join preserves the total
-- for first=0 and empty pages. The caller supplies only fixed sort expressions.
WITH matched AS MATERIALIZED (
    SELECT p.*, {sort} AS ordering
    {filters}
    AND ($23::uuid[] IS NULL OR (p.id=ANY($23) AND forge_repository_code_readable(p.id,$1)))
), page AS (
    SELECT * FROM matched
    WHERE ($19::bigint IS NULL OR ordering {after} $18::text::{kind}
           OR (ordering=$18::text::{kind} AND api_id<$19))
      AND ($21::bigint IS NULL OR ordering {before} $20::text::{kind}
           OR (ordering=$20::text::{kind} AND api_id>$21))
    ORDER BY ordering {direction},api_id {tie_breaker} LIMIT $22
)
SELECT total, {project_fields}, {cursor} AS cursor_value
FROM (SELECT count(*) AS total FROM matched) AS counts
LEFT JOIN page p ON true
LEFT JOIN namespaces n ON n.id=p.namespace_id
ORDER BY p.ordering {direction},p.api_id {tie_breaker}
