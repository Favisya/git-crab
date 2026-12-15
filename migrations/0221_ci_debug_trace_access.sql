ALTER TABLE ci_jobs ADD COLUMN debug_trace_enabled boolean NOT NULL DEFAULT false;

UPDATE ci_jobs SET debug_trace_enabled=true
WHERE octet_length(trace)>0 AND (
    (yaml_variables->>'CI_DEBUG_TRACE') ~* '^(true|t|yes|y|1|on)$'
    OR (yaml_variables->>'CI_DEBUG_SERVICES') ~* '^(true|t|yes|y|1|on)$'
);
