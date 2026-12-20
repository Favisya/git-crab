# shellcheck shell=bash
# The CE clock and the Forge clock may differ. Preserve each source timestamp.
ce -c "WITH history AS (
        SELECT user_id,entity_id,visited_at,
            lag(visited_at) OVER (PARTITION BY user_id,entity_id ORDER BY visited_at) AS previous
        FROM projects_visits
    ) SELECT json_agg(json_build_object('username',u.username,'project',v.entity_id,
        'visited_at',v.visited_at) ORDER BY u.username,v.entity_id,v.visited_at)
    FROM history v LEFT JOIN users u ON u.id=v.user_id
    HAVING bool_and(isfinite(v.visited_at) AND
        (v.previous IS NULL OR v.visited_at-v.previous>interval '15 minutes'))" > "$source/visits"
# The standalone README adds an Owner visit to the CI project. Older
# checkpoints have only the UI visit and the two role-specific Git visits.
ci_visit=null
if [[ -n ${E8_A:-} ]]; then
    ci_visit=$(jq -er --argjson ci "$(jq -er .projects.ci "$manifest")" '
      .rounds.A.state.ce.supplemental |
      if has("standalone_readme") then select(.standalone_readme.passed==true) | $ci
      else "null" end' "$E8_A")
fi
jq -e --slurpfile c "$E7_CE_CREDS" --argjson git "$git_id" --argjson ui "$ui_id" --argjson ci "$ci_visit" '
    (map(select(.username==$c[0].owner.username and .project==$ui))|length) as $owner_visits |
    ($owner_visits>=1 and $owner_visits<=23) and all(.[]; .visited_at != null) and
    (map([.username,.project]) | sort)==([
      (range($owner_visits) | [$c[0].owner.username,$ui]),
      [$c[0].reporter.username,$git],[$c[0].developer.username,$git],
      (if $ci!=null then [$c[0].owner.username,$ci] else empty end)
    ] | sort)' "$source/visits" >/dev/null
target_db -v visits="$(<"$source/visits")" <<'SQL'
INSERT INTO navigation_namespace_visits(username, project_id, visited_at)
SELECT v.username,p.id,v.visited_at
FROM json_to_recordset(:'visits'::json) v(username text, project bigint, visited_at timestamptz)
LEFT JOIN projects p ON p.api_id=v.project;
SQL
