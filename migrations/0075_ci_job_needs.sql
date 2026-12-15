-- NULL retains classic stage ordering. An empty array opts out of stage barriers.
ALTER TABLE ci_jobs ADD COLUMN needs text[];
CREATE VIEW ci_job_artifact_sources AS
SELECT consumer.id AS consumer, prior.id AS producer
FROM ci_jobs consumer JOIN ci_jobs prior ON prior.pipeline_id=consumer.pipeline_id
 AND ((consumer.needs IS NULL AND prior.stage_index<consumer.stage_index)
      OR (consumer.needs IS NOT NULL AND prior.name=ANY(consumer.needs)))
WHERE prior.status='success' AND NOT prior.retried
  AND (consumer.dependencies IS NULL OR prior.name=ANY(consumer.dependencies));
