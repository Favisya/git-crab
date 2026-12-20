# shellcheck shell=bash
# Only the disabled Developer token is portable. The collector does not
# read the source token digest. Active client credentials stay local.
revoked_record() {
    local platform=$1 sql=$2 source_side=$3
    if [[ $platform == ce ]]; then
        "$sql" -v name="$E7_LABEL-$source_side-revoked" -v origin="$source_side" <<'SQL'
SELECT jsonb_build_object('name', t.name, 'username', u.username, 'expires', t.expires_at,
    'created', t.created_at, 'revoked', t.updated_at, 'used', t.last_used_at AT TIME ZONE 'UTC',
    'ips', ARRAY(SELECT host(ip_address) FROM personal_access_token_last_used_ips
        WHERE personal_access_token_id=t.id ORDER BY updated_at DESC))
FROM personal_access_tokens t JOIN users u ON u.id=t.user_id
WHERE t.name=:'name' AND t.revoked AND t.description IS NULL AND t.scopes=E'---\n- api\n'
    AND (SELECT count(*) FROM personal_access_tokens WHERE name=:'name')=1
    AND (:'origin'='ce' OR t.token_digest IS NULL)
    AND NOT (t.impersonation OR t.granular OR t.sudo OR t.expire_notification_delivered
        OR t.after_expiry_notification_delivered)
    AND t.seven_days_notification_sent_at IS NULL AND t.thirty_days_notification_sent_at IS NULL
    AND t.sixty_days_notification_sent_at IS NULL AND t.group_id IS NULL
    AND t.previous_personal_access_token_id IS NULL AND t.updated_at>=t.created_at;
SQL
    else
        "$sql" -v name="$E7_LABEL-$source_side-revoked" <<'SQL'
SELECT jsonb_build_object('name', name, 'username', username, 'expires', expires_at,
    'created', created_at AT TIME ZONE 'UTC', 'revoked', revoked_at AT TIME ZONE 'UTC',
    'used', last_used_at AT TIME ZONE 'UTC', 'ips', last_used_ips)
FROM personal_access_tokens WHERE name=:'name' AND revoked_at>=created_at
    AND (SELECT count(*) FROM personal_access_tokens WHERE name=:'name')=1
    AND description='' AND NOT description_provided AND scopes=ARRAY['api']::text[]
    AND granular_scopes IS NULL;
SQL
    fi
}

capture_revoked() {
    local platform=$1 sql=$2 record=$3
    revoked_record "$platform" "$sql" "$platform" > "$record"
    # Older standalone checkpoints have no credential scenario. A recorded
    # revocation must resolve to exactly one usable audit record.
    if [[ -n ${E8_A:-} ]]; then
        jq -e --arg side "$platform" --argjson count "$(wc -l < "$record")" '
          .rounds.A.state[$side].supplemental |
          if has("credential_revocation") then .credential_revocation.passed==true and $count==1
          else $count==0 end' "$E8_A" >/dev/null
    fi
}

restore_revoked() {
    local platform=$1 sql=$2 record=$3 source_side=ce
    [[ -s $record ]] || return 0
    if [[ $platform == ce ]]; then source_side=forge; fi
    jq -es --arg name "$E7_LABEL-$source_side-revoked" '
      length==1 and (.[0] | .name==$name and (.username|test("^e8[0-9a-f]{12}developer$"))
      and .expires!=null and .created!=null and .revoked!=null and (.ips|length)<=1)' "$record" >/dev/null
    if [[ $platform == ce ]]; then
        # Reuse the target account's organization. A NULL digest cannot
        # authenticate and does not expose a credential to an interrupted run.
        "$sql" -v record="$(<"$record")" <<'SQL'
WITH inserted AS (
    INSERT INTO personal_access_tokens(user_id, organization_id, user_type, name, scopes, expires_at,
        created_at, updated_at, revoked, last_used_at)
    SELECT u.id, p.organization_id, p.user_type, r.name, p.scopes, r.expires,
        r.created, r.revoked, true, r.used AT TIME ZONE 'UTC'
    FROM jsonb_to_record(:'record'::jsonb) r(name text, username text, expires date,
        created timestamp, revoked timestamp, used timestamp)
    JOIN users u ON u.username=r.username JOIN personal_access_tokens p ON p.user_id=u.id
    WHERE NOT p.revoked AND p.scopes=E'---\n- api\n'
      AND NOT EXISTS (SELECT FROM personal_access_tokens WHERE name=r.name)
    RETURNING id, organization_id, last_used_at
)
INSERT INTO personal_access_token_last_used_ips(personal_access_token_id, organization_id,
    ip_address, created_at, updated_at)
SELECT id, organization_id, address::inet, last_used_at, last_used_at
FROM inserted, jsonb_array_elements_text(:'record'::jsonb->'ips') address;
SQL
    else
        "$sql" -v record="$(<"$record")" <<'SQL'
INSERT INTO personal_access_tokens(username, name, digest, scopes, expires_at, created_at,
    revoked_at, last_used_at, last_used_ips, description_provided)
SELECT username, name, sha256(gen_random_uuid()::text::bytea), ARRAY['api'], expires,
    created AT TIME ZONE 'UTC', revoked AT TIME ZONE 'UTC', used AT TIME ZONE 'UTC', ips, false
FROM jsonb_to_record(:'record'::jsonb) r(name text, username text, expires date,
    created timestamp, revoked timestamp, used timestamp, ips text[])
WHERE NOT EXISTS (SELECT FROM personal_access_tokens WHERE name=r.name);
SQL
    fi
    revoked_record "$platform" "$sql" "$source_side" | cmp "$record" -
}
