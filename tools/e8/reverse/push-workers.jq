# CE 19.6.2 considers refs in push order, up to git_push_pipeline_limit
# (zero means unlimited). The synthetic mirror sends sorted heads then tags.
# A and B can have identical project paths, so ignore the old project's jobs.
($refs | split("\n") | map(select(length > 0) | split("\t")[1]) |
    if $limit == 0 then . else .[:$limit] end | sort) as $expected |
[inputs | fromjson? | select(
    .class=="CreatePipelineWorker" and .job_status=="done" and
    ."meta.caller_id"=="Repositories::PostReceiveWorker" and
    ."meta.project"==$project and .args[3]=="push" and
    (.created_at | type)=="string" and .created_at >= $created
)] as $jobs |
($expected | length) > 0 and
($jobs | map(.correlation_id) | unique | length)==1 and
($jobs[0].correlation_id | strings | length) > 0 and
($jobs | map(.args[2]) | sort)==$expected
