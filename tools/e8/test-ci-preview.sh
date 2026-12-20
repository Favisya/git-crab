#!/usr/bin/env bash
# Test only the read caches emitted by the two pipeline forms in this fixture.
set -euo pipefail
jq -ne -L tools/e8 '
    include "ci-preview";
    {project_id:4,user_id:2,sha:("a"*40)} as $owner |
    {project_id:1,user_id:3,sha:("b"*40)} as $developer |
    [range(1;23) | $owner + {iid:.,source:5,ref:"main"}] as $legacy |
    ($legacy | .[1] += {ref:"e8-proof-a",source:1}) as $ci |
    {queue:"default",class:"ReactiveCaching::LowUrgencyWorker"} as $cache |
    "Ci::PipelineCreation::FindPipelineInputsService" as $inputs |
    "Ci::ListConfigVariablesService" as $variables |
    all([[$inputs,"4|2|web|main",$owner.sha],[$variables,"4-2",$owner.sha,"main"]][];
        $cache + {args:.} | preview_job($legacy; $developer) and preview_job($ci; $developer)) and
    all(["main","refs/heads/main"][];
        . as $ref |
        all([[$inputs,"1|3|web|"+$ref,$developer.sha],[$variables,"1-3",$developer.sha,$ref]][];
            $cache + {args:.} |
            preview_job($ci; $developer) and
            (all([. + {class:"UnknownWorker"},. + {queue:"unknown"},
                (.args[0]="OtherService"), (.args[1]="1-2"), (.args[2]=$owner.sha),
                (.args += ["extra"]) ][]; preview_job($ci; $developer) | not)))) and
    all([[$inputs,"1|3|web|refs/tags/main",$developer.sha],[$inputs,"1|3|api|main",$developer.sha],
         [$variables,"1-3",$developer.sha,"feature"],[$variables,"4-3",$developer.sha,"main"]][];
        $cache + {args:.} | preview_job($ci; $developer) | not)
' >/dev/null
