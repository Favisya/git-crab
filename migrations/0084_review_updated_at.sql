ALTER TABLE reviews ADD COLUMN updated_at timestamptz;

UPDATE reviews r SET updated_at = greatest(
    r.created_at,
    (SELECT max(c.updated_at) FROM review_comments c WHERE c.review_id=r.id),
    (SELECT max(a.created_at) FROM review_activity a WHERE a.review_id=r.id),
    (SELECT max(i.source_updated_at) FROM gitlab_review_imports i WHERE i.review_id=r.id)
);

ALTER TABLE reviews ALTER COLUMN updated_at SET NOT NULL;
ALTER TABLE reviews ALTER COLUMN updated_at SET DEFAULT now();

CREATE FUNCTION forge_touch_review_activity() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    UPDATE reviews SET updated_at=greatest(updated_at, NEW.created_at) WHERE id=NEW.review_id;
    RETURN NEW;
END
$$;

CREATE TRIGGER review_activity_updated_at AFTER INSERT ON review_activity
    FOR EACH ROW EXECUTE FUNCTION forge_touch_review_activity();
