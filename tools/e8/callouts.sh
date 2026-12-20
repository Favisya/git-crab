# shellcheck shell=bash
# Reading README.md in CE can dismiss a repository hint. Compare logical
# names and UTC microseconds, since user IDs differ after the exchange.
callout_rows() {
    local platform=$1 sql=$2
    if [[ $platform == ce ]]; then
        "$sql" <<'SQL'
SELECT coalesce(jsonb_agg(jsonb_build_object('username',u.username,
    'feature',CASE c.feature_name WHEN 121 THEN 'file_tree_browser_popover'
                                  WHEN 129 THEN 'inline_blame_popover' END,
    'dismissed',to_char(c.dismissed_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'))
    ORDER BY u.username COLLATE "C",c.feature_name),'[]'::jsonb)
FROM user_callouts c LEFT JOIN users u ON u.id=c.user_id;
SQL
    elif [[ $platform == forge ]]; then
        "$sql" <<'SQL'
SELECT coalesce(jsonb_agg(jsonb_build_object('username',username,'feature',feature_name,
    'dismissed',to_char(dismissed_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'))
    ORDER BY username COLLATE "C",feature_name COLLATE "C"),'[]'::jsonb)
FROM user_callout_dismissals;
SQL
    else
        return 1
    fi
}

restore_callouts() {
    local platform=$1 sql=$2 file=$3
    # A null name represents an unsupported CE feature. Never discard it.
    jq -se 'length==1 and (.[0] | type=="array" and length<=8 and
        all(.[]; (.username|type=="string") and
           (.feature=="file_tree_browser_popover" or .feature=="inline_blame_popover") and
           (.dismissed|type=="string" and endswith("Z"))) and
        (unique_by([.username,.feature])|length)==length)' "$file" >/dev/null || return 1
    if [[ $platform == ce ]]; then
        "$sql" -v rows="$(<"$file")" <<'SQL' || return 1
INSERT INTO user_callouts(user_id,feature_name,dismissed_at)
SELECT u.id, CASE r.feature WHEN 'file_tree_browser_popover' THEN 121 WHEN 'inline_blame_popover' THEN 129 END,
       r.dismissed
FROM jsonb_to_recordset(:'rows'::jsonb) r(username text,feature text,dismissed timestamptz)
LEFT JOIN users u ON u.username=r.username
ON CONFLICT (user_id,feature_name) DO NOTHING;
SQL
    elif [[ $platform == forge ]]; then
        "$sql" -v rows="$(<"$file")" <<'SQL' || return 1
INSERT INTO user_callout_dismissals(username,feature_name,dismissed_at)
SELECT username,feature,dismissed
FROM jsonb_to_recordset(:'rows'::jsonb) r(username text,feature text,dismissed timestamptz)
ON CONFLICT (username,feature_name) DO NOTHING;
SQL
    else
        return 1
    fi
    callout_rows "$platform" "$sql" | cmp "$file" -
}
