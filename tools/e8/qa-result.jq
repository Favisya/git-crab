select(length==1) | .[0] |
($coverage[0].qa | keys) as $ids |
select(.summary.example_count==($ids|length) and .summary.errors_outside_of_examples_count==0 and
    (($rc==0 and .summary.failure_count==0) or ($rc==1 and .summary.failure_count>0)) and
    (.examples | map(.id) | sort)==$ids) |
($log | gsub("\u001b\\[[0-9;]*m";"") | split("\n") |
    map(select(contains("Starting test: ")) | split("Starting test: ")[1])) as $messages |
select(($messages|sort)==(.examples | map(.full_description) | sort) and
    ($starts | map({id,full_description}) | sort_by(.id))==(.examples | map({id,full_description}) | sort_by(.id)) and
    all(.examples[]; .status=="passed" or .status=="failed" or .status=="pending") and
    (.examples | map(select(.status=="failed")) | length)==.summary.failure_count and
    (.examples | map(select(.status=="pending")) | length)==.summary.pending_count) |
select(all(.examples[] | select(.status=="passed") | $coverage[0].qa[.id].snippet | select(.!=null);
    . as $expected | any($created[]; {title,visibility}==$expected))) |
select(all(.examples[] | select(.status=="passed" and (.id|contains("/repository/files_spec.rb[")));
    .id as $id | any($projects[0][]; .example==$id and .marked))) |
.examples | map({key:.id, value:{id,status,started:true,mode:$mode}}) | from_entries
