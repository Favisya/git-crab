ALTER TABLE ci_jobs ADD COLUMN artifact_dotenv_paths text[] NOT NULL DEFAULT '{}';

CREATE TABLE ci_job_dotenv_reports (
    job_id bigint PRIMARY KEY REFERENCES ci_jobs(id) ON DELETE CASCADE,
    filename text NOT NULL,
    size integer NOT NULL CHECK (size > 0 AND size < 5120),
    digest bytea NOT NULL CHECK (octet_length(digest)=32),
    encrypted_variables bytea NOT NULL,
    expires_at timestamptz
);
CREATE INDEX ci_job_dotenv_expiry ON ci_job_dotenv_reports(expires_at,job_id)
    WHERE expires_at IS NOT NULL;

CREATE VIEW ci_job_local_dependencies AS
SELECT consumer.id AS consumer, prior.id AS producer
FROM ci_jobs consumer JOIN ci_jobs prior ON prior.pipeline_id=consumer.pipeline_id
 AND ((consumer.needs IS NULL AND prior.stage_index<consumer.stage_index)
      OR (consumer.needs IS NOT NULL AND prior.name=ANY(consumer.needs)))
WHERE NOT prior.retried
  AND (consumer.dependencies IS NULL OR prior.name=ANY(consumer.dependencies));

CREATE OR REPLACE VIEW ci_job_artifact_sources AS
SELECT source.consumer,source.producer
FROM ci_job_local_dependencies source JOIN ci_jobs prior ON prior.id=source.producer
WHERE prior.status='success'
UNION ALL SELECT consumer,producer FROM ci_job_cross_artifact_sources;
