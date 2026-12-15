ALTER TABLE reviews ADD COLUMN api_id bigint GENERATED ALWAYS AS IDENTITY UNIQUE;
ALTER TABLE reviews ADD COLUMN iid bigint;
ALTER TABLE reviews ADD COLUMN description text NOT NULL DEFAULT '';
WITH ranked AS (
    SELECT id,row_number() OVER(PARTITION BY project_id ORDER BY created_at,id) AS n FROM reviews
)
UPDATE reviews SET iid=ranked.n FROM ranked WHERE reviews.id=ranked.id;
ALTER TABLE reviews ALTER COLUMN iid SET NOT NULL;
ALTER TABLE reviews ADD UNIQUE(project_id,iid);
CREATE TABLE review_counters (
    project_id uuid PRIMARY KEY REFERENCES projects(id),
    last_iid bigint NOT NULL CHECK(last_iid>0)
);
INSERT INTO review_counters(project_id,last_iid) SELECT project_id,max(iid) FROM reviews GROUP BY project_id;
