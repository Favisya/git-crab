use super::{Probe, Project, check, page_info};
use serde_json::json;

pub(super) fn run(p: &mut Probe, git: &Project, ci: &Project, ui: &Project) {
    let own = format!("gid://gitlab/User/{}", p.creds["owner"]["id"]);
    let other = format!("gid://gitlab/User/{}", p.creds["outsider"]["id"]);
    let off = json!({"gitpodEnabled":false});
    check(
        p,
        "query getApplicationInfo { gitpodEnabled }",
        &json!({}),
        off.clone(),
        off,
    );
    check(
        p,
        "query getUser { currentUser { id callouts { nodes { featureName } } } }",
        &json!({}),
        json!({"currentUser":{"id":own,"callouts":{"nodes":[{"featureName":"FILE_TREE_BROWSER_POPOVER"}]}}}),
        json!({"currentUser":{"id":other,"callouts":{"nodes":[]}}}),
    );
    let gitpod = |id: &str| json!({"currentUser":{"__typename":"CurrentUser","id":id,"gitpodEnabled":false,"preferencesGitpodPath":null,"profileEnableGitpodPath":null}});
    check(
        p,
        "query getUserGitpodInfo { currentUser { __typename id gitpodEnabled preferencesGitpodPath
        profileEnableGitpodPath } }",
        &json!({}),
        gitpod(&own),
        gitpod(&other),
    );

    let permissions = json!({"accessTokenPermissions":{"entries":673,
        "sha256":"983ab0d2e479becd98cda7c6a5d48a684f47d3ccd087dace465381019d5c7119"}});
    check(p,"query getAccessTokenPermissions { accessTokenPermissions { name action description category
        categoryName resource resourceName resourceDescription boundaries } }",&json!({}),permissions.clone(),permissions);

    let mut author = super::profile(p, ui, "owner");
    check(p,"query currentUser { currentUser { ...User } } fragment User on User { id avatarUrl name username webUrl
        webPath }",&json!({}),
        json!({"currentUser":author}),json!({"currentUser":super::profile(p,ui,"outsider")}));
    let issue = format!("gid://gitlab/Issue/{}", p.state["marker"]["id"]);
    author["type"] = json!("HUMAN");
    author["status"] = json!(null);
    author["compositeIdentityEnforced"] = json!(false);
    ui.check(p,"owner","query issueAssignees($fullPath: ID! $iid: String!) { namespace: project(fullPath: $fullPath) { id
        issuable: issue(iid: $iid) { id author { ...UserWithType ...UserAvailability compositeIdentityEnforced
        } assignees { nodes { ...UserWithType ...UserAvailability compositeIdentityEnforced } } } } } fragment
        User on User { id avatarUrl name username webUrl webPath } fragment UserAvailability on User { status {
        availability } } fragment UserWithType on User { ...User type }",
        json!({"fullPath":ui.path,"iid":p.state["marker"]["iid"].to_string()}),
        json!({"issuable":{"id":issue,"author":author,"assignees":{"nodes":[]}}}));

    let owner = p.creds["owner"]["username"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let name = git.path.rsplit('/').next().unwrap();
    let visit = |project: &Project| {
        let name = project.path.rsplit('/').next().unwrap();
        json!({"id":format!("gid://gitlab/Project/{}",project.id),"name":name,
            "namespace":format!("{owner} / {name}"),"avatarUrl":null,"fullPath":project.path})
    };
    let visits = if p.state["supplemental"].get("standalone_readme").is_some() {
        vec![visit(ci), visit(ui)]
    } else {
        vec![visit(ui)]
    };
    check(p, "query CurrentUserFrecentProjects { frecentProjects { id name namespace: nameWithNamespace avatarUrl
        fullPath } }",&json!({}),json!({"frecentProjects":visits}),json!({"frecentProjects":[]}));

    let id = format!("gid://gitlab/Project/{}", git.id);
    let full_name = format!("{owner} / {name}");
    let project = json!({"id":id,"name":name,"fullPath":git.path});
    check(p, "query getUserGroupsAndProjects($id: UserID $search: String $fullPath: ID! $hasSearch: Boolean!) {
        projects(membership: true search: $search searchNamespaces: true) { nodes { id name fullPath } }
        user(id: $id) { id groups(search: $search) { nodes { id name fullPath projectsCount
        descendantGroupsCount } } } projectByFullPath: project(fullPath: $fullPath) @include(if: $hasSearch) {
        id name fullPath } groupByFullPath: group(fullPath: $fullPath) @include(if: $hasSearch) { id name
        fullPath projectsCount descendantGroupsCount } }",&json!({"id":own,"search":name,"fullPath":git.path,"hasSearch":true}),
        json!({"user":{"id":own,"groups":{"nodes":[]}},"projects":{"nodes":[project]},"projectByFullPath":project,"groupByFullPath":null}),
        json!({"user":{"id":own,"groups":null},"projects":{"nodes":[]},"projectByFullPath":null,"groupByFullPath":null}));
    check(p, "query getUserPersonalAccessTokens( $id: UserID $first: Int $last: Int $before: String $after: String
        $sort: AccessTokenSort $state: AccessTokenState $revoked: Boolean $expiresBefore: Date $expiresAfter:
        Date $createdBefore: Time $createdAfter: Time $lastUsedBefore: Time $lastUsedAfter: Time $search:
        String ) { user(id: $id) { id personalAccessTokens( first: $first last: $last before: $before after:
        $after sort: $sort state: $state revoked: $revoked expiresBefore: $expiresBefore expiresAfter:
        $expiresAfter createdBefore: $createdBefore createdAfter: $createdAfter lastUsedBefore: $lastUsedBefore
        lastUsedAfter: $lastUsedAfter search: $search ) { nodes { id name description granular sudo revoked
        active lastUsedAt createdAt expiresAt lastUsedIps scopes { __typename ... on AccessTokenLegacyScope {
        value } ... on AccessTokenGranularScope { access namespace { id name fullName fullPath webUrl avatarUrl
        } group { id name fullName fullPath webUrl avatarUrl projectsCount descendantGroupsCount } project { id
        name fullName: nameWithNamespace fullPath webUrl avatarUrl } permissions { name action description
        category categoryName resource resourceName resourceDescription boundaries } } } } pageInfo {
        ...PageInfo } } } } fragment PageInfo on PageInfo { hasNextPage hasPreviousPage startCursor endCursor }",&json!({"id":own,"revoked":true}),
        json!({"user":{"id":own,"personalAccessTokens":{"nodes":[],"pageInfo":page_info()}}}),
        json!({"user":{"id":own,"personalAccessTokens":null}}));
    check(
        p,
        r#"query getPipelineSchedulesQuery( $projectPath: ID! $status: PipelineScheduleStatus $ids: [ID!] = null
        $sortValue: PipelineScheduleSort $first: Int $last: Int $prevPageCursor: String = "" $nextPageCursor:
        String = "" ) { currentUser { id username } project(fullPath: $projectPath) { id projectPlanLimits {
        ciPipelineSchedules } pipelineSchedules( status: $status ids: $ids sort: $sortValue first: $first last:
        $last after: $nextPageCursor before: $prevPageCursor ) { count nodes { id description cron cronTimezone
        ref forTag editPath refPath refForDisplay lastPipeline { id detailedStatus { id group icon label text
        detailsPath } } active nextRunAt realNextRun owner { id username avatarUrl name webPath } inputs {
        nodes { name value } } variables { nodes { id variableType key value } } userPermissions {
        playPipelineSchedule updatePipelineSchedule adminPipelineSchedule } } pageInfo { ...PageInfo } } } }
        fragment PageInfo on PageInfo { hasNextPage hasPreviousPage startCursor endCursor }"#,
        &json!({"projectPath":git.path}),
        json!({"currentUser":{"id":own,"username":owner},"project":{"id":id,"projectPlanLimits":{"ciPipelineSchedules":10},"pipelineSchedules":{"count":0,"nodes":[],"pageInfo":page_info()}}}),
        json!({"currentUser":{"id":other,"username":p.creds["outsider"]["username"]},"project":null}),
    );
    let vars = json!({"search":name});
    let empty = json!({"projects":{"nodes":[]}});
    check(p, "query projectsAutocomplete($search: String) { projects(search: $search searchNamespaces: true) { nodes
        { id name fullPath avatarUrl } } }",&vars,
        json!({"projects":{"nodes":[{"id":id,"name":name,"fullPath":git.path,"avatarUrl":null}]}}),empty.clone());
    check(
        p,
        r#"query searchTodosProjects($search: String) { projects(search: $search membership: true sort:
        "updated_at_desc" first: 20) { nodes { id name fullPath } } }"#,
        &vars,
        json!({"projects":{"nodes":[{"id":id,"name":name,"fullPath":git.path}]}}),
        empty.clone(),
    );
    check(p, "query searchUserProjectsToMove($search: String $sort: String) { projects( search: $search
        searchNamespaces: true minAccessLevel: PLANNER withIssuesEnabled: true sort: $sort ) { nodes { id name
        nameWithNamespace fullPath } } }",&vars,
        json!({"projects":{"nodes":[{"id":id,"name":name,"nameWithNamespace":full_name,"fullPath":git.path}]}}),empty.clone());
    check(
        p,
        r#"query searchUserProjectsWithIssuesEnabled($search: String) { projects( search: $search membership: true
        withIssuesEnabled: true sort: "latest_activity_desc" ) { nodes { id name nameWithNamespace webUrl
        fullPath } } }"#,
        &vars,
        json!({"projects":{"nodes":[{"id":id,"name":name,"nameWithNamespace":full_name,"webUrl":git.url,"fullPath":git.path}]}}),
        empty.clone(),
    );
    check(
        p,
        r#"query searchUserProjectsWithMergeRequestsEnabled($search: String) { projects( search: $search
        membership: true withMergeRequestsEnabled: true sort: "latest_activity_desc" ) { nodes { id name
        nameWithNamespace webUrl } } }"#,
        &vars,
        json!({"projects":{"nodes":[{"id":id,"name":name,"nameWithNamespace":full_name,"webUrl":git.url}]}}),
        empty,
    );

    let page =
        |nodes: serde_json::Value| json!({"projects":{"nodes":nodes,"pageInfo":page_info()}});
    let vars = json!({"search":name,"first":20});
    check(
        p,
        r#"query getProjects( $search: String! $after: String = "" $first: Int! $searchNamespaces: Boolean = false
        $sort: String $membership: Boolean = true $minAccessLevel: AccessLevelEnum ) { projects( search:
        $search after: $after first: $first membership: $membership minAccessLevel: $minAccessLevel
        searchNamespaces: $searchNamespaces sort: $sort ) { nodes { id name nameWithNamespace } pageInfo {
        ...PageInfo } } } fragment PageInfo on PageInfo { hasNextPage hasPreviousPage startCursor endCursor }"#,
        &vars,
        page(json!([{"id":id,"name":name,"nameWithNamespace":full_name}])),
        page(json!([])),
    );
    check(
        p,
        r#"query accessTokensGetProjects( $search: String = "" $after: String = "" $first: Int = null $ids: [ID!]
        = null ) { projects( search: $search after: $after first: $first ids: $ids membership: true
        searchNamespaces: true sort: "UPDATED_ASC" ) { nodes { id name nameWithNamespace avatarUrl } pageInfo {
        ...PageInfo } } } fragment PageInfo on PageInfo { hasNextPage hasPreviousPage startCursor endCursor }"#,
        &json!({"search":name,"first":20,"ids":[id]}),
        page(json!([{"id":id,"name":name,"nameWithNamespace":full_name,"avatarUrl":null}])),
        page(json!([])),
    );
    check(
        p,
        r#"query jiraGetProjects( $search: String! $after: String = "" $first: Int! $searchNamespaces: Boolean =
        false $sort: String $membership: Boolean = true $active: Boolean = true ) { projects( search: $search
        after: $after first: $first membership: $membership searchNamespaces: $searchNamespaces sort: $sort
        active: $active ) { nodes { id name nameWithNamespace fullPath avatarUrl path repository { empty }
        userPermissions { pushCode } } pageInfo { ...PageInfo } } } fragment PageInfo on PageInfo { hasNextPage
        hasPreviousPage startCursor endCursor }"#,
        &vars,
        page(
            json!([{"id":id,"name":name,"nameWithNamespace":full_name,"avatarUrl":null,"fullPath":git.path,
            "path":name,"repository":{"empty":false},"userPermissions":{"pushCode":true}}]),
        ),
        page(json!([])),
    );
}

pub(super) fn project_views(p: &mut Probe, git: &Project, id: &str) {
    // CE editions intentionally select only the project ID on these two views.
    let vars = json!({"fullPath":git.path});
    git.check(p,"reporter","query ProjectAutoRemediationProfileCE($fullPath: ID!) { project(fullPath: $fullPath) { id } }",vars.clone(),json!({}));
    git.check(p,"developer","query getMRCodequalityAndSecurityReports($fullPath: ID!) { project(fullPath: $fullPath) { id } }",vars,json!({}));
    let vars = json!({"fullPath":git.path,"mergeRequestIid":"1"});
    git.check(p,"owner","query getPipelinesDownstream($fullPath: ID! $mergeRequestIid: String! $ids: [ID!]) { project(fullPath:
        $fullPath) { id mergeRequest(iid: $mergeRequestIid) { id pipelines(ids: $ids) { nodes { id
        ...PipelineDownstreamListItem } } } } } fragment PipelineDownstreamListItem on Pipeline { id
        downstream(first: 3) { count nodes { id iid name path detailedStatus { ...CiIcon name tooltip label }
        project { id fullPath name } sourceJob { id name retried } } } } fragment CiIcon on DetailedStatus { id
        icon text detailsPath }",vars,json!({"mergeRequest":{"id":id,"pipelines":{"nodes":[]}}}));
    let count = if p.state["events"] == 88 { 2 } else { 1 };
    git.check(p,"reporter","query getProjectMergeRequestsCount( $fullPath: ID! $search: String $in: [IssuableSearchableField!]
        $approvedBy: [String!] $assigneeUsernames: String $assigneeWildcardId: AssigneeWildcardId
        $reviewerUsername: String $reviewerWildcardId: ReviewerWildcardId $authorUsername: String $draft:
        Boolean $labelName: [String!] $releaseTag: String $mergeUser: String $milestoneTitle: String
        $milestoneWildcardId: MilestoneWildcardId $myReactionEmoji: String $sourceBranches: [String!]
        $targetBranches: [String!] $deployedBefore: Time $deployedAfter: Time $environmentName: String
        $subscribed: SubscriptionStatus $mergedBefore: Time $mergedAfter: Time $not:
        MergeRequestsResolverNegatedParams $or: UnionedMergeRequestFilterInput $maxCount: Int ) { namespace:
        project(fullPath: $fullPath) { id openedMergeRequests: mergeRequests( state: opened search: $search in:
        $in approvedBy: $approvedBy assigneeUsername: $assigneeUsernames assigneeWildcardId:
        $assigneeWildcardId reviewerUsername: $reviewerUsername reviewerWildcardId: $reviewerWildcardId
        authorUsername: $authorUsername draft: $draft labelName: $labelName releaseTag: $releaseTag mergedBy:
        $mergeUser milestoneTitle: $milestoneTitle milestoneWildcardId: $milestoneWildcardId myReactionEmoji:
        $myReactionEmoji sourceBranches: $sourceBranches targetBranches: $targetBranches deployedBefore:
        $deployedBefore deployedAfter: $deployedAfter environmentName: $environmentName subscribed: $subscribed
        mergedBefore: $mergedBefore mergedAfter: $mergedAfter not: $not or: $or ) { count(limit: $maxCount) }
        mergedMergeRequests: mergeRequests( state: merged search: $search in: $in approvedBy: $approvedBy
        assigneeUsername: $assigneeUsernames assigneeWildcardId: $assigneeWildcardId reviewerUsername:
        $reviewerUsername reviewerWildcardId: $reviewerWildcardId authorUsername: $authorUsername draft: $draft
        labelName: $labelName releaseTag: $releaseTag mergedBy: $mergeUser milestoneTitle: $milestoneTitle
        milestoneWildcardId: $milestoneWildcardId myReactionEmoji: $myReactionEmoji sourceBranches:
        $sourceBranches targetBranches: $targetBranches deployedBefore: $deployedBefore deployedAfter:
        $deployedAfter environmentName: $environmentName subscribed: $subscribed mergedBefore: $mergedBefore
        mergedAfter: $mergedAfter not: $not or: $or ) { count(limit: $maxCount) } closedMergeRequests:
        mergeRequests( state: closed search: $search in: $in approvedBy: $approvedBy assigneeUsername:
        $assigneeUsernames assigneeWildcardId: $assigneeWildcardId reviewerUsername: $reviewerUsername
        reviewerWildcardId: $reviewerWildcardId authorUsername: $authorUsername draft: $draft labelName:
        $labelName releaseTag: $releaseTag mergedBy: $mergeUser milestoneTitle: $milestoneTitle
        milestoneWildcardId: $milestoneWildcardId myReactionEmoji: $myReactionEmoji sourceBranches:
        $sourceBranches targetBranches: $targetBranches deployedBefore: $deployedBefore deployedAfter:
        $deployedAfter environmentName: $environmentName subscribed: $subscribed mergedBefore: $mergedBefore
        mergedAfter: $mergedAfter not: $not or: $or ) { count(limit: $maxCount) } allMergeRequests:
        mergeRequests( state: all search: $search in: $in approvedBy: $approvedBy assigneeUsername:
        $assigneeUsernames assigneeWildcardId: $assigneeWildcardId reviewerUsername: $reviewerUsername
        reviewerWildcardId: $reviewerWildcardId authorUsername: $authorUsername draft: $draft labelName:
        $labelName releaseTag: $releaseTag mergedBy: $mergeUser milestoneTitle: $milestoneTitle
        milestoneWildcardId: $milestoneWildcardId myReactionEmoji: $myReactionEmoji sourceBranches:
        $sourceBranches targetBranches: $targetBranches deployedBefore: $deployedBefore deployedAfter:
        $deployedAfter environmentName: $environmentName subscribed: $subscribed mergedBefore: $mergedBefore
        mergedAfter: $mergedAfter not: $not or: $or ) { count(limit: $maxCount) } } }",json!({"fullPath":git.path}),
        json!({"openedMergeRequests":{"count":count},"allMergeRequests":{"count":count},"closedMergeRequests":{"count":0},"mergedMergeRequests":{"count":0}}));
    let vars = json!({"projectPath":git.path,"iid":"1"});
    git.check(p,"reporter","query securityReportsDownloadPaths( $projectPath: ID! $iid: String! $reportTypes:
        [SecurityReportTypeEnum!] ) { project(fullPath: $projectPath) { id mergeRequest(iid: $iid) { id
        headPipeline { id jobs(securityReportTypes: $reportTypes) { nodes { id name artifacts { nodes { id
        downloadPath fileType } } } } } } } }",vars.clone(),json!({"mergeRequest":{"id":id,"headPipeline":null}}));
    git.check(p,"developer","query securityReportDownloadPaths( $projectPath: ID! $iid: String! $reportTypes:
        [SecurityReportTypeEnum!] ) { project(fullPath: $projectPath) { id mergeRequest(iid: $iid) { id
        headPipeline { id jobs(securityReportTypes: $reportTypes) { nodes { id name artifacts { nodes { id
        downloadPath fileType } } } } } } } }",vars,json!({"mergeRequest":{"id":id,"headPipeline":null}}));
    git.check(p,"owner",r#"query getJobArtifacts( $projectPath: ID! $firstPageSize: Int $lastPageSize: Int $prevPageCursor: String
        = "" $nextPageCursor: String = "" ) { project(fullPath: $projectPath) { id jobs( withArtifacts: true
        first: $firstPageSize last: $lastPageSize after: $nextPageCursor before: $prevPageCursor ) { nodes { id
        name webPath detailedStatus { ...CiIcon } pipeline { id iid path } refName refPath shortSha commitPath
        finishedAt browseArtifactsPath artifacts { nodes { id name fileType downloadPath size expireAt } } }
        pageInfo { ...PageInfo } } } } fragment CiIcon on DetailedStatus { id icon text detailsPath } fragment
        PageInfo on PageInfo { hasNextPage hasPreviousPage startCursor endCursor }"#,json!({"projectPath":git.path}),
        json!({"jobs":{"nodes":[],"pageInfo":page_info()}}));
}
