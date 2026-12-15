ALTER TABLE ci_pipelines
    ALTER COLUMN push_receipt DROP NOT NULL,
    ADD COLUMN checkout_id uuid,
    ADD COLUMN source text NOT NULL DEFAULT 'push' CHECK (source IN ('push','api')),
    ADD COLUMN tag boolean NOT NULL DEFAULT false;

UPDATE ci_pipelines SET checkout_id=push_receipt;
ALTER TABLE ci_pipelines ALTER COLUMN checkout_id SET NOT NULL,
    ADD UNIQUE (checkout_id),
    ADD CHECK ((source='push' AND push_receipt IS NOT NULL AND checkout_id=push_receipt)
        OR (source='api' AND push_receipt IS NULL));
