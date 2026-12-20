# Validate the complete owner delta before returning any project to purge.
($coverage[0].qa | keys | map(select(startswith("./qa/specs/features/api/3_create/repository/files_spec.rb[")))) as $ids |
($starts | map(select(has("project")))) as $fixtures |
select(($fixtures | unique_by(.id) | length)==($fixtures | length) and
    ($fixtures | unique_by(.project) | length)==($fixtures | length) and
    all($fixtures[]; (.id as $id | $ids | index($id)!=null) and
        (.project | test("^api-basics-[0-9a-f]{16}\\z")))) |
select(($before[0] - .)==[]) |
(. - $before[0]) |
map(. as $p |
    ($p.marked_for_deletion_on!=null) as $marked |
    [$fixtures[] | ($user+"/"+.project) as $path |
        select($p.path_with_namespace==$path or
            ($marked and $p.path_with_namespace==($path+"-deletion_scheduled-"+($p.id|tostring)))) |
        {example:.id, id:$p.id, path:$path, marked:$marked}] |
    if length==1 and $p.id>($before[0] | map(.id) | max // 0) then .[0]
    else error("unexpected QA project") end) |
select((unique_by(.example)|length)==length)
