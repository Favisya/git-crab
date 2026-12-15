use super::{Probe, Project};
use serde_json::json;

pub(super) fn run(p: &mut Probe, git: &Project, id: &str) {
    let vars = json!({"projectPath":git.path,"iid":"1"});
    let author = format!("gid://gitlab/User/{}", p.creds["developer"]["id"]);
    git.check(p, "reporter",
        "query reviewDrawer($projectPath: ID!, $iid: String!) {
            project(fullPath: $projectPath) { id mergeRequest(iid: $iid) {
                id allowsMultipleReviewers author { id } userPermissions { canApprove updateMergeRequest }
                reviewers { nodes { id } } approvedBy { nodes { id } }
            } }
        }",
        vars.clone(),
        json!({"mergeRequest":{"id":id,"allowsMultipleReviewers":false,"author":{"id":author},
            "userPermissions":{"canApprove":false,"updateMergeRequest":false},
            "reviewers":{"nodes":[]},"approvedBy":{"nodes":[]}}}));
    git.check(
        p,
        "reporter",
        "query workInProgress($projectPath: ID!, $iid: String!) {
            project(fullPath: $projectPath) { id mergeRequest(iid: $iid) {
                id shouldBeRebased sourceBranchProtected userPermissions { pushToSourceBranch }
            } }
        }",
        vars.clone(),
        json!({"mergeRequest":{"id":id,"shouldBeRebased":false,"sourceBranchProtected":false,
            "userPermissions":{"pushToSourceBranch":false}}}),
    );
    git.check(
        p,
        "reporter",
        r#"query getState($projectPath: ID!, $iid: String!) {
            project(fullPath: $projectPath) { id archived onlyAllowMergeIfPipelineSucceeds
                mergeRequest(iid: $iid) {
                    id autoMergeEnabled commitCount preparing @gl_introduced(version: "19.6.0")
                    mergeError state userPermissions { canMerge } draft
                }
            }
        }"#,
        vars.clone(),
        json!({"archived":false,"onlyAllowMergeIfPipelineSucceeds":false,"mergeRequest":{"id":id,
            "autoMergeEnabled":false,"commitCount":22,"preparing":false,"mergeError":null,
            "state":"opened","userPermissions":{"canMerge":false},"draft":false}}),
    );
    git.check(p, "reporter",
        "query approvedBy($projectPath: ID!, $iid: String!) {
            project(fullPath: $projectPath) { id mergeRequest(iid: $iid) {
                id approvedBy { nodes { ...User } } userPermissions { canApprove }
            } }
        }
        fragment User on User { id avatarUrl name username webUrl webPath }",
        vars.clone(),
        json!({"mergeRequest":{"id":id,"approvedBy":{"nodes":[]},"userPermissions":{"canApprove":false}}}));
    git.check(
        p,
        "reporter",
        "query mergeRequestEventTypeQuery($projectPath: ID!, $iid: String!) {
            project(fullPath: $projectPath) { id mergeRequest(iid: $iid) {
                id pipelines(first: 1) { nodes { id mergeRequestEventType } }
            } }
        }",
        vars,
        json!({"mergeRequest":{"id":id,"pipelines":{"nodes":[]}}}),
    );
    sidebar(p, git, id);
    approvals(p, git, id);
    pipelines(p, git, id);
}

fn sidebar(p: &mut Probe, git: &Project, id: &str) {
    let vars = json!({"fullPath":git.path,"iid":"1"});
    git.check(p, "reporter",
        "query addReviewerPermissions($fullPath: ID!, $iid: String!) {
            project(fullPath: $fullPath) { id mergeRequest(iid: $iid) {
                id userPermissions { adminMergeRequest canMerge }
            } }
        }",
        vars.clone(),
        json!({"mergeRequest":{"id":id,"userPermissions":{"adminMergeRequest":false,"canMerge":false}}}));
    git.check(
        p,
        "reporter",
        "query mergeRequestReviewers($fullPath: ID!, $iid: String!) {
            namespace: project(fullPath: $fullPath) { id issuable: mergeRequest(iid: $iid) {
                id reviewers { nodes { ...User ...UserAvailability type mergeRequestInteraction {
                    canMerge canUpdate approved reviewState ...ReviewersApplicableApprovalRules
                } } }
                userPermissions { adminMergeRequest updateMergeRequest }
            } }
        }
        fragment User on User { id avatarUrl name username webUrl webPath }
        fragment UserAvailability on User { status { availability } }
        fragment ReviewersApplicableApprovalRules on UserMergeRequestInteraction { approved }",
        vars.clone(),
        json!({"issuable":{"id":id,"reviewers":{"nodes":[]},
            "userPermissions":{"adminMergeRequest":false,"updateMergeRequest":false}}}),
    );
    git.check(
        p,
        "reporter",
        "query mergeRequestMilestone($fullPath: ID!, $iid: String!) {
            namespace: project(fullPath: $fullPath) { id issuable: mergeRequest(iid: $iid) {
                id attribute: milestone { ...MilestoneFragment }
            } }
        }
        fragment MilestoneFragment on Milestone { id title webUrl: webPath dueDate expired }",
        vars.clone(),
        json!({"issuable":{"id":id,"attribute":null}}),
    );
    git.check(
        p,
        "reporter",
        "query mergeRequestLabels($fullPath: ID!, $iid: String!) {
            namespace: project(fullPath: $fullPath) { id issuable: mergeRequest(iid: $iid) {
                id supportsLockOnMerge labels { nodes { ...Label lockOnMerge } }
            } }
        }
        fragment Label on Label { id title description color textColor }",
        vars.clone(),
        json!({"issuable":{"id":id,"supportsLockOnMerge":false,"labels":{"nodes":[]}}}),
    );
    git.check(
        p,
        "reporter",
        "query mergeRequestTodos($fullPath: ID!, $iid: String!) {
            namespace: project(fullPath: $fullPath) { id issuable: mergeRequest(iid: $iid) {
                id currentUserTodos(state: pending) { nodes { id } }
            } }
        }",
        vars.clone(),
        json!({"issuable":{"id":id,"currentUserTodos":{"nodes":[]}}}),
    );
    git.check(p, "reporter",
        "query mergeRequestSubscribed($fullPath: ID!, $iid: String!) {
            namespace: project(fullPath: $fullPath) { id issuable: mergeRequest(iid: $iid) { id subscribed } }
        }",
        vars.clone(),json!({"issuable":{"id":id,"subscribed":false}}));
    git.check(p, "reporter",
        r#"query mergeRequestTimeTracking($fullPath: ID!, $iid: String!) {
            namespace: project(fullPath: $fullPath) { id issuable: mergeRequest(iid: $iid) {
                ...MergeRequestTimeTrackingFragment humanTimeEstimate timeEstimate
            } }
        }
        fragment TimelogFragment on Timelog {
            __typename id timeSpent user { id name } spentAt note { id body } summary
            userPermissions { deleteTimelog @gl_introduced(version: "19.6.0") }
        }
        fragment MergeRequestTimeTrackingFragment on MergeRequest {
            __typename id humanTotalTimeSpent totalTimeSpent timelogs { nodes { ...TimelogFragment } }
        }"#,
        vars,
        json!({"issuable":{"__typename":"MergeRequest","id":id,"humanTotalTimeSpent":null,
            "totalTimeSpent":0,"timelogs":{"nodes":[]},"humanTimeEstimate":null,"timeEstimate":0}}));
}

fn approvals(p: &mut Probe, git: &Project, id: &str) {
    // Both branches exist in A. Only B has a second review, on feature-03.
    let row = |id: &str| json!({"id":id,"approved":false,"approvedBy":{"nodes":[]}});
    let mut nodes = vec![row(id)];
    if p.state["events"] == 88 {
        let second = p.lookup(
            "developer",
            &format!("/projects/{}/merge_requests/2", git.id),
        );
        nodes.push(row(&format!("gid://gitlab/MergeRequest/{}", second["id"])));
    }
    // Both workloads append to file-00.bin. CE restricts blob filters to
    // reviews created within the last 30 days.
    let since = chrono::Utc::now() - chrono::Duration::days(28);
    git.check(p, "reporter",
        "query getOpenMrCountForBlobPath($projectPath: ID! $targetBranch: [String!]
            $blobPath: String! $createdAfter: Time!) {
            project(fullPath: $projectPath) { id mergeRequests(
                state: opened targetBranches: $targetBranch blobPath: $blobPath createdAfter: $createdAfter
            ) { count } }
        }",
        json!({"projectPath":git.path,"targetBranch":["main"],"blobPath":"file-00.bin",
            "createdAfter":since.to_rfc3339()}),
        json!({"mergeRequests":{"count":nodes.len()}}));
    git.check(p, "reporter",
        "query getProjectMergeRequestsApprovals(
            $fullPath: ID! $sort: MergeRequestSort $state: MergeRequestState $search: String
            $approvedBy: [String!] $assigneeUsernames: String $assigneeWildcardId: AssigneeWildcardId
            $reviewerUsername: String $reviewerWildcardId: ReviewerWildcardId $authorUsername: String
            $draft: Boolean $labelName: [String!] $releaseTag: String $mergeUser: String
            $milestoneTitle: String $milestoneWildcardId: MilestoneWildcardId $myReactionEmoji: String
            $sourceBranches: [String!] $targetBranches: [String!] $deployedBefore: Time $deployedAfter: Time
            $environmentName: String $mergedBefore: Time $mergedAfter: Time
            $not: MergeRequestsResolverNegatedParams $or: UnionedMergeRequestFilterInput
            $beforeCursor: String $afterCursor: String $firstPageSize: Int $lastPageSize: Int
        ) {
            namespace: project(fullPath: $fullPath) { id mergeRequests(
                sort: $sort state: $state search: $search approvedBy: $approvedBy
                assigneeUsername: $assigneeUsernames assigneeWildcardId: $assigneeWildcardId
                reviewerUsername: $reviewerUsername reviewerWildcardId: $reviewerWildcardId
                authorUsername: $authorUsername draft: $draft labelName: $labelName
                releaseTag: $releaseTag mergedBy: $mergeUser milestoneTitle: $milestoneTitle
                milestoneWildcardId: $milestoneWildcardId myReactionEmoji: $myReactionEmoji
                sourceBranches: $sourceBranches targetBranches: $targetBranches
                deployedBefore: $deployedBefore deployedAfter: $deployedAfter environmentName: $environmentName
                mergedBefore: $mergedBefore mergedAfter: $mergedAfter not: $not or: $or
                before: $beforeCursor after: $afterCursor first: $firstPageSize last: $lastPageSize
            ) { nodes { id ...MergeRequestApprovalFragment } } }
        }
        fragment MergeRequestApprovalFragment on MergeRequest { approved approvedBy { nodes { id } } }",
        json!({"fullPath":git.path,"sourceBranches":["feature-01","feature-03"],"sort":"CREATED_ASC"}),
        json!({"mergeRequests":{"nodes":nodes}}));
}

fn pipelines(p: &mut Probe, git: &Project, id: &str) {
    git.check(p, "reporter",
        r#"query getMergeRequestPipelines($mergeRequestIid: String! $fullPath: ID! $first: Int
            $last: Int $after: String $before: String) {
            project(fullPath: $fullPath) { id fullPath mergeRequest(iid: $mergeRequestIid) {
                id iid title webPath sourceBranch
                pipelines(first: $first, last: $last, after: $after, before: $before) {
                    count nodes { ...MergeRequestPipelineListItem } pageInfo { ...PageInfo }
                }
            } }
        }
        fragment PipelineListItemBase on Pipeline {
            id iid detailedStatus { ...CiIcon name } finishedAt duration name ref refPath commitPath
            commitTitle @gl_introduced(version: "19.5.0") commitAuthorName @gl_introduced(version: "19.5.0")
            commitAuthorGravatar @gl_introduced(version: "19.5.0")
            commit { id shortId title webPath author { id avatarUrl webPath name } }
            user { id name webPath avatarUrl } source latest yamlErrors failureReason configSource stuck
            type path retryable cancelable stages { nodes { id name detailedStatus { ...CiIcon name tooltip } } }
            mergeRequestEventType project { id fullPath isForked } hasManualActions hasScheduledActions
            failedJobsCount userPermissions { cancelPipeline updatePipeline }
        }
        fragment MergeRequestPipelineListItem on Pipeline { ...PipelineListItemBase }
        fragment CiIcon on DetailedStatus { id icon text detailsPath }
        fragment PageInfo on PageInfo { hasNextPage hasPreviousPage startCursor endCursor }"#,
        json!({"mergeRequestIid":"1","fullPath":git.path,"first":20}),
        json!({"fullPath":git.path,"mergeRequest":{"id":id,"iid":"1","title":"Review",
            "webPath":format!("/{}/-/merge_requests/1",git.path),"sourceBranch":"feature-01",
            "pipelines":{"count":0,"nodes":[],"pageInfo":{"hasNextPage":false,"hasPreviousPage":false,
                "startCursor":null,"endCursor":null}}}}));
}
