CREATE INDEX ci_pipelines_successful_artifact_ref ON ci_pipelines(project_id, branch, id DESC)
    WHERE status='success';
