ALTER TABLE projects
    ADD COLUMN ci_forward_deployment_enabled boolean NOT NULL DEFAULT true,
    ADD COLUMN ci_forward_deployment_rollback_allowed boolean NOT NULL DEFAULT true;

-- A deployment gets its ID when its job first becomes eligible, which can be
-- later than a deployment from a newer pipeline.
CREATE FUNCTION ci_job_has_outdated_deployment(job bigint) RETURNS boolean
LANGUAGE sql STABLE
AS $$
    SELECT EXISTS(
        SELECT FROM ci_deployment_details current_deployment
        JOIN projects p ON p.id=current_deployment.project_id
        JOIN ci_jobs j ON j.id=current_deployment.job_id
        CROSS JOIN LATERAL (
            SELECT d.id,d.sha
            FROM ci_deployment_details d
            WHERE d.environment_id=current_deployment.environment_id AND d.status='success'
            ORDER BY d.finished_at DESC NULLS LAST,d.id DESC
            LIMIT 1
        ) latest
        WHERE current_deployment.job_id=job
          AND p.ci_forward_deployment_enabled
          AND (NOT p.ci_forward_deployment_rollback_allowed OR j.status NOT IN ('success','failed','canceled','skipped'))
          AND current_deployment.id<latest.id AND current_deployment.sha<>latest.sha
    )
$$;
