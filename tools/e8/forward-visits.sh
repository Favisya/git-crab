# shellcheck shell=bash
# The CE clock and the Forge clock may differ. Preserve each source timestamp.
ce -c "SELECT json_agg(json_build_object('username',u.username,'project',v.entity_id,
        'visited_at',v.visited_at) ORDER BY u.username)
    FROM projects_visits v LEFT JOIN users u ON u.id=v.user_id" > "$source/visits"
jq -e --slurpfile c "$E7_CE_CREDS" --argjson git "$git_id" --argjson ui "$ui_id" '
    all(.[]; .visited_at != null) and
    (map([.username,.project]) | sort)==([
      [$c[0].owner.username,$ui],[$c[0].reporter.username,$git],[$c[0].developer.username,$git]
    ] | sort)' "$source/visits" >/dev/null
target_db -v visits="$(<"$source/visits")" <<'SQL'
INSERT INTO navigation_project_visits(username, project_id, visited_at)
SELECT v.username,p.id,v.visited_at
FROM json_to_recordset(:'visits'::json) v(username text, project bigint, visited_at timestamptz)
LEFT JOIN projects p ON p.api_id=v.project;
SQL
