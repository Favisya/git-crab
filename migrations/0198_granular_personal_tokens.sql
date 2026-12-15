ALTER TABLE personal_access_tokens ADD COLUMN granular_scopes JSONB;
ALTER TABLE personal_access_tokens DROP CONSTRAINT personal_access_tokens_scopes_check;
ALTER TABLE personal_access_tokens ADD CONSTRAINT personal_access_tokens_scopes_check CHECK (
    (granular_scopes IS NULL AND cardinality(scopes)>0 AND scopes <@ ARRAY[
        'api','read_api','read_repository','write_repository','read_registry','write_registry','self_rotate'
    ]::text[])
    OR (granular_scopes IS NOT NULL AND scopes='{}' AND jsonb_typeof(granular_scopes)='array'
        AND granular_scopes<>'[]')
);

CREATE FUNCTION forge_touch_personal_token(token_id BIGINT, peer TEXT) RETURNS VOID LANGUAGE SQL AS $$
    UPDATE personal_access_tokens t SET
        last_used_at=CASE WHEN t.last_used_at IS NULL OR t.last_used_at < CURRENT_TIMESTAMP-interval '10 minutes'
            THEN clock_timestamp() ELSE t.last_used_at END,
        last_used_ips=CASE WHEN peer IS NOT NULL AND NOT peer=ANY(t.last_used_ips)
              AND (t.last_used_at IS NULL OR t.last_used_at < CURRENT_TIMESTAMP-interval '1 minute')
            THEN array_prepend(peer,t.last_used_ips[1:4]) ELSE t.last_used_ips END
    WHERE t.id=token_id AND t.revoked_at IS NULL
      AND (t.last_used_at IS NULL OR t.last_used_at < CURRENT_TIMESTAMP-interval '10 minutes'
        OR (peer IS NOT NULL AND NOT peer=ANY(t.last_used_ips)
            AND t.last_used_at < CURRENT_TIMESTAMP-interval '1 minute'))
$$;
