# CE schedules two short-lived read caches when a user opens the pipeline form.
# Bind the arguments to a single observed identity and commit. The project
# with the Runner has an exported history. The Git project has no pipelines.
def preview_key($row; $ref):
    (.args == ["Ci::PipelineCreation::FindPipelineInputsService",
        "\($row.project_id)|\($row.user_id)|web|\($ref)",$row.sha] or
     .args == ["Ci::ListConfigVariablesService",
        "\($row.project_id)-\($row.user_id)",$row.sha,$ref]);

def preview_job($ci; $git):
    . as $job |
    .class=="ReactiveCaching::LowUrgencyWorker" and .queue=="default" and
    ($ci | length)==22 and
    all($ci[];
        ((.ref=="main" and .source==5) or (.iid==2 and .ref=="e8-proof-a" and .source==1)) and
        (.sha | test("^[0-9a-f]{40}$")) and .project_id>0 and .user_id>0) and
    (all($ci[]; . as $pipeline | $job | preview_key($pipeline; "main")) or
     ($git.project_id>0 and $git.user_id>0 and ($git.sha|test("^[0-9a-f]{40}$")) and
      (preview_key($git; "main") or preview_key($git; "refs/heads/main"))));
