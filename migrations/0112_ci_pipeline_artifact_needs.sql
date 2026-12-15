ALTER TABLE ci_jobs ADD COLUMN cross_pipeline_needs jsonb NOT NULL DEFAULT '[]'::jsonb;

CREATE TABLE ci_job_cross_artifact_sources (
    consumer bigint NOT NULL REFERENCES ci_jobs(id) ON DELETE CASCADE,
    producer bigint NOT NULL REFERENCES ci_jobs(id) ON DELETE CASCADE,
    PRIMARY KEY (consumer,producer),
    CHECK (consumer<>producer)
);
CREATE INDEX ci_job_cross_sources_producer ON ci_job_cross_artifact_sources(producer);

CREATE OR REPLACE VIEW ci_job_artifact_sources AS
SELECT consumer.id AS consumer, prior.id AS producer
FROM ci_jobs consumer JOIN ci_jobs prior ON prior.pipeline_id=consumer.pipeline_id
 AND ((consumer.needs IS NULL AND prior.stage_index<consumer.stage_index)
      OR (consumer.needs IS NOT NULL AND prior.name=ANY(consumer.needs)))
WHERE prior.status='success' AND NOT prior.retried
  AND (consumer.dependencies IS NULL OR prior.name=ANY(consumer.dependencies))
UNION ALL SELECT consumer,producer FROM ci_job_cross_artifact_sources;
