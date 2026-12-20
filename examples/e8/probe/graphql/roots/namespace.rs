use super::{Probe, Project, check, page_info};
use serde_json::{Value, json};

fn namespace_id(p: &Probe, ui: &Project, marker: &Value, wi: &str) -> Option<String> {
    // Resolve the local namespace GID against the UI project's full path and
    // the already verified issue. The namespace and project IDs need not match.
    let doc = json!({"query":"query resolveNamespace($path: ID!, $iid: String!) {
        namespace(fullPath: $path) { id fullPath workItem(iid: $iid) { id title } }
    }","variables":{"path":ui.path,"iid":marker["iid"].to_string()}});
    let (200, body) = p.api("owner", "/api/graphql", Some(&doc), None).ok()? else {
        return None;
    };
    let id = body["data"]["namespace"]["id"].as_str()?;
    let n = id
        .strip_prefix("gid://gitlab/Namespaces::ProjectNamespace/")?
        .parse::<u64>()
        .ok()?;
    (n>0 && body==json!({"data":{"namespace":{"id":id,"fullPath":ui.path,"workItem":{"id":wi,"title":p.state["origin"]}}}})).then(||id.to_owned())
}

// Keep the first system note after the title retry and the database exchange.
// Check the GIDs and the link target before normalizing generated identifiers.
pub(super) fn normalize_note(body: &mut Value) -> Option<()> {
    let discussions = body.pointer_mut("/data/namespace/workItem/features/notes/discussions")?;
    // CE passes cursor_for_next_page to ExternallyPaginatedArray. Its
    // hasNextPage is the presence of that opaque cursor, including in B.
    let page = discussions.get_mut("pageInfo")?;
    if page["hasNextPage"].as_bool()? {
        if page["endCursor"].as_str()?.trim().is_empty() {
            return None;
        }
        page["endCursor"] = Value::Null;
    } else if !page.get("endCursor")?.is_null() {
        return None;
    }
    let row = discussions.pointer_mut("/nodes/0")?;
    let discussion = row["id"]
        .as_str()?
        .strip_prefix("gid://gitlab/Discussion/")?;
    if discussion.len() != 40 || !discussion.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    row["id"] = Value::Null;
    let note = row.pointer_mut("/notes/nodes/0")?;
    let id = note["id"]
        .as_str()?
        .strip_prefix("gid://gitlab/Note/")?
        .parse::<u64>()
        .ok()?;
    let metadata = note["systemNoteMetadata"]["id"]
        .as_str()?
        .strip_prefix("gid://gitlab/SystemNoteMetadata/")?
        .parse::<u64>()
        .ok()?;
    if id == 0 || metadata == 0 || note["createdAt"] != note["lastEditedAt"] {
        return None;
    }
    chrono::DateTime::parse_from_rfc3339(note["createdAt"].as_str()?).ok()?;
    note["url"] = json!(note["url"].as_str()?.strip_suffix(&format!("#note_{id}"))?);
    note["id"] = Value::Null;
    note["createdAt"] = Value::Null;
    note["lastEditedAt"] = Value::Null;
    note["systemNoteMetadata"]["id"] = Value::Null;
    Some(())
}

fn title_change(p: &Probe, ui: &Project, iid: &str, author: &Value) -> Value {
    let title = p.state["origin"].as_str().unwrap_or_default();
    let text = format!(
        r#"changed title from <code class="idiff"><span class="idiff left right deletion">Origin pending</span></code> to <code class="idiff"><span class="idiff left right addition">{title}</span></code>"#
    );
    let note = json!({
        "id":null,"body":format!("<p>{text}</p>"),"bodyHtml":format!(r#"<p dir="auto">{text}</p>"#),
        "system":true,"internal":false,"imported":false,"systemNoteIconName":"pencil",
        "createdAt":null,"lastEditedAt":null,"url":format!("{}/-/work_items/{iid}",ui.url),
        "authorIsContributor":false,"maxAccessLevelOfAuthor":"Owner","externalAuthor":null,
        "lastEditedBy":null,"author":author,"awardEmoji":{"nodes":[]},
        "userPermissions":{"adminNote":false,"awardEmoji":true},"systemNoteMetadata":{"id":null}
    });
    let mut page = page_info();
    // Round B also changes the description. Its new note follows this one.
    page["hasNextPage"] = json!(p.state["events"] == 88);
    json!({"pageInfo":page,"nodes":[{"id":null,"resolved":false,"resolvable":false,
        "resolvedBy":null,"userPermissions":{"resolveNote":false},"notes":{"nodes":[note]}}]})
}

pub(super) fn run(p: &mut Probe, ui: &Project) {
    let marker = p.state["marker"].clone();
    let iid = marker["iid"].to_string();
    let wi = format!("gid://gitlab/WorkItem/{}", marker["id"]);
    let ns = namespace_id(p, ui, &marker, &wi);
    let full_path = json!({"fullPath":ui.path});
    let item = json!({"fullPath":ui.path,"iid":iid});
    let owner = super::profile(p, ui, "owner");
    let discussion = title_change(p, ui, &iid, &owner);
    let mut read = |doc: &str, variables: &Value, mut fields: Value| {
        fields["id"] = json!(ns);
        check(
            p,
            doc,
            variables,
            if ns.is_some() {
                json!({"namespace":fields})
            } else {
                Value::Null
            },
            json!({"namespace":null}),
        );
    };
    read(
        "query namespaceId($fullPath: ID!) { namespace(fullPath: $fullPath) { id } }",
        &full_path,
        json!({}),
    );
    read(
        "query namespaceMergeRequestsEnabled($fullPath: ID!) { namespace(fullPath: $fullPath) { id
        mergeRequestsEnabled } }",
        &full_path,
        json!({"mergeRequestsEnabled":true}),
    );
    read("query createWorkItemFeatures($fullPath: ID!) { namespace(fullPath: $fullPath) { id availableFeatures {
        hasEpicsFeature } } }",&full_path,json!({"availableFeatures":{"hasEpicsFeature":false}}));
    read("query getAsyncSuperSidebarData($fullPath: ID!) { namespace(fullPath: $fullPath) { id sidebar {
        ...SuperSideBarCount } } } fragment SuperSideBarCount on NamespaceSidebar { openIssuesCount
        openMergeRequestsCount openWorkItemsCount }",&full_path,json!({"sidebar":{"openIssuesCount":2,"openMergeRequestsCount":0,"openWorkItemsCount":2}}));
    let source = |kind: &str| format!("/{}/-/autocomplete_sources/{kind}?type=WorkItem", ui.path);
    read("query namespacePaths( $fullPath: ID! $iidForAutocompleteSources: String $iidForMarkdownPreview: String
        $workItemTypeId: String ) { namespace(fullPath: $fullPath) { id markdownPaths {
        autocompleteSourcesPath(iid: $iidForAutocompleteSources workItemTypeId: $workItemTypeId)
        markdownPreviewPath(iid: $iidForMarkdownPreview) uploadsPath } } }",&full_path,
        json!({"markdownPaths":{"autocompleteSourcesPath":{
            "commands":source("commands"), "contacts":source("contacts"), "issues":source("issues"),
            "labels":source("labels"), "members":source("members"), "mergeRequests":source("merge_requests"),
            "milestones":source("milestones"), "snippets":source("snippets"), "wikis":source("wikis")},
            "markdownPreviewPath":format!("/{}/-/preview_markdown?target_type=WorkItem",ui.path),
            "uploadsPath":format!("/{}/uploads",ui.path)}}));
    read("query getWorkItemsCountOnly( $excludeProjects: Boolean = false $excludeGroupWorkItems: Boolean = false
        $includeDescendants: Boolean = true $iid: String $fullPath: ID! $search: String $sort: WorkItemSort
        $state: IssuableState $assigneeWildcardId: AssigneeWildcardId $assigneeUsernames: [String!]
        $authorUsername: String $closedAfter: Time $closedBefore: Time $confidential: Boolean $createdAfter:
        Time $createdBefore: Time $dueAfter: Time $dueBefore: Time $labelName: [String!] $milestoneTitle:
        [String!] $milestoneWildcardId: MilestoneWildcardId $myReactionEmoji: String $subscribed:
        SubscriptionStatus $updatedAfter: Time $updatedBefore: Time $workItemTypeIds: [WorkItemsTypeID!]
        $crmOrganizationId: String $crmContactId: String $releaseTag: [String!] $releaseTagWildcardId:
        ReleaseTagWildcardId $hierarchyFilters: HierarchyFilterInput $in: [IssuableSearchableField!] $not:
        NegatedWorkItemFilterInput $or: UnionedWorkItemFilterInput $afterCursor: String $beforeCursor: String
        $firstPageSize: Int $lastPageSize: Int $countLimit: Int ) { namespace(fullPath: $fullPath) { id name
        workItems( iid: $iid excludeProjects: $excludeProjects excludeGroupWorkItems: $excludeGroupWorkItems
        includeDescendants: $includeDescendants search: $search sort: $sort state: $state assigneeUsernames:
        $assigneeUsernames assigneeWildcardId: $assigneeWildcardId authorUsername: $authorUsername closedAfter:
        $closedAfter closedBefore: $closedBefore confidential: $confidential createdAfter: $createdAfter
        createdBefore: $createdBefore dueBefore: $dueBefore dueAfter: $dueAfter labelName: $labelName
        milestoneTitle: $milestoneTitle milestoneWildcardId: $milestoneWildcardId myReactionEmoji:
        $myReactionEmoji subscribed: $subscribed updatedAfter: $updatedAfter updatedBefore: $updatedBefore
        workItemTypeIds: $workItemTypeIds crmContactId: $crmContactId crmOrganizationId: $crmOrganizationId
        releaseTag: $releaseTag releaseTagWildcardId: $releaseTagWildcardId hierarchyFilters: $hierarchyFilters
        in: $in not: $not or: $or after: $afterCursor before: $beforeCursor first: $firstPageSize last:
        $lastPageSize ) { count(limit: $countLimit) } } }",&item,
        json!({"name":ui.path.rsplit('/').next().unwrap(),"workItems":{"count":1}}));
    read("query hasWorkItems( $fullPath: ID! $workItemTypeIds: [WorkItemsTypeID!] $includeDescendants: Boolean =
        true ) { namespace(fullPath: $fullPath) { id workItems(workItemTypeIds: $workItemTypeIds
        includeDescendants: $includeDescendants) { count(limit: 1) } } }",&full_path,json!({"workItems":{"count":2}}));
    read("query savedViews( $fullPath: ID! $subscribedOnly: Boolean $sort: WorkItemsSavedViewsSort $search:
        String $first: Int $after: String ) { namespace(fullPath: $fullPath) { id savedViews( subscribedOnly:
        $subscribedOnly sort: $sort search: $search first: $first after: $after ) { nodes { id name description
        subscribed isPrivate updatedAt author { ...User } lastUpdatedBy { ...User } userPermissions {
        updateSavedView deleteSavedView updateSavedViewVisibility } } pageInfo { ...PageInfo } } } } fragment
        PageInfo on PageInfo { hasNextPage hasPreviousPage startCursor endCursor } fragment User on User { id
        avatarUrl name username webUrl webPath }",&full_path,json!({"savedViews":{"nodes":[],"pageInfo":page_info()}}));
    read("query workItemEmailParticipantsByIid($fullPath: ID! $iid: String!) { namespace(fullPath: $fullPath) {
        id workItem(iid: $iid) { id iid features { emailParticipants { type emailParticipants { nodes { email }
        } } } } } }",&item,json!({"workItem":{"id":wi,"iid":iid,"features":{"emailParticipants":{"type":"EMAIL_PARTICIPANTS","emailParticipants":{"nodes":[]}}}}}));
    read("query workItemCurrentUserTodos($fullPath: ID! $iid: String!) { namespace(fullPath: $fullPath) { id
        workItem(iid: $iid) { id features { currentUserTodos { ...WorkItemCurrentUserTodos } } } } } fragment
        WorkItemCurrentUserTodos on WorkItemWidgetCurrentUserTodos { type currentUserTodos(state: pending) {
        nodes { id state } } }",&item,json!({"workItem":{"id":wi,"features":{"currentUserTodos":{"type":"CURRENT_USER_TODOS","currentUserTodos":{"nodes":[]}}}}}));
    read("query workItemLinkedItems($fullPath: ID! $iid: String!) { namespace(fullPath: $fullPath) { id
        workItem(iid: $iid) { id features { ...WorkItemLinkedItemsFeaturesFragment } } } } fragment Label on
        Label { id title description color textColor } fragment User on User { id avatarUrl name username
        webUrl webPath } fragment BaseWorkItemChildMetadataFeatures on WorkItemFeatures { assignees {
        allowsMultipleAssignees canInviteMembers assignees { nodes { ...User } } } labels { allowsScopedLabels
        labels { nodes { ...Label } } } startAndDueDate { startDate dueDate } milestone { milestone {
        ...MilestoneFragment } } } fragment MilestoneFragment on Milestone { expired id title state startDate
        dueDate webPath projectMilestone } fragment WorkItemChildMetadataFeatures on WorkItemFeatures {
        ...BaseWorkItemChildMetadataFeatures } fragment WorkItemLinkedItemsFeaturesFragment on WorkItemFeatures
        { linkedItems { type linkedItems { nodes { linkId linkType workItemState workItem { id iid confidential
        namespace { id fullPath } author { id username } workItemType { id name iconName } title titleHtml
        state createdAt closedAt webUrl reference(full: true) widgets(onlyTypes: [LINKED_ITEMS]) {
        ...WorkItemMetadataWidgets } features { hierarchy { parent { ...WorkItemParentFields } }
        ...WorkItemChildMetadataFeatures } } } } } } fragment WorkItemMetadataWidgets on WorkItemWidget { type
        } fragment WorkItemParentFields on WorkItem { id iid title titleHtml webUrl confidential namespace { id
        fullPath } workItemType { id name iconName } }",&item,json!({"workItem":{"id":wi,"features":{"linkedItems":{"type":"LINKED_ITEMS","linkedItems":{"nodes":[]}}}}}));
    read("query workItemLinkedResources($fullPath: ID! $iid: String!) { namespace(fullPath: $fullPath) { id
        workItem(iid: $iid) { id features { linkedResources { ...WorkItemLinkedResources } } } } } fragment
        WorkItemLinkedResources on WorkItemWidgetLinkedResources { type linkedResources { nodes { url } } }",&item,json!({"workItem":{"id":wi,"features":{"linkedResources":{"type":"LINKED_RESOURCES","linkedResources":{"nodes":[]}}}}}));
    read("query openChildItemCount($fullPath: ID! $iid: String!) { namespace(fullPath: $fullPath) { id
        workItem(iid: $iid) { id features { hierarchy { rolledUpCountsByType { countsByState { opened all
        closed } workItemType { id name iconName } } } } } } }",&item,json!({"workItem":{"id":wi,"features":{"hierarchy":{"rolledUpCountsByType":[{"countsByState":{"opened":0,"all":0,"closed":0},"workItemType":{"id":"gid://gitlab/WorkItems::Type/5","name":"Task","iconName":"work-item-task"}}]}}}}));
    read(
        r#"query workItemTimeTracking($fullPath: ID! $iid: String!) { namespace(fullPath: $fullPath) { id
        workItem(iid: $iid) { id features { timeTracking { type timeEstimate humanReadableAttributes {
        timeEstimate } timelogs { nodes { ...TimelogFragment } } totalTimeSpent } } } } } fragment
        TimelogFragment on WorkItemTimelog { __typename id timeSpent user { id name } spentAt note { id body }
        summary userPermissions { deleteTimelog @gl_introduced(version: "19.6.0") } }"#,
        &item,
        json!({"workItem":{"id":wi,"features":{"timeTracking":{"type":"TIME_TRACKING","timeEstimate":0,"humanReadableAttributes":{"timeEstimate":null},"timelogs":{"nodes":[]},"totalTimeSpent":0}}}}),
    );
    read("query projectWorkItemAwardEmojis($fullPath: ID! $iid: String! $after: String $pageSize: Int) {
        namespace(fullPath: $fullPath) { id workItem(iid: $iid) { id iid features { awardEmoji { type
        newCustomEmojiPath upvotes downvotes awardEmoji(first: $pageSize after: $after) { pageInfo {
        ...PageInfo } nodes { ...AwardEmojiFragment } } } } } } } fragment PageInfo on PageInfo { hasNextPage
        hasPreviousPage startCursor endCursor } fragment AwardEmojiFragment on AwardEmoji { name user { id name
        } }",&item,json!({"workItem":{"id":wi,"iid":iid,"features":{"awardEmoji":{"type":"AWARD_EMOJI","newCustomEmojiPath":null,"upvotes":0,"downvotes":0,"awardEmoji":{"pageInfo":page_info(),"nodes":[]}}}}}));
    read("query workItemParticipants($fullPath: ID! $iid: String!) { namespace(fullPath: $fullPath) { id
        workItem(iid: $iid) { id features { participants { type participants { count nodes { ...User } } } } }
        } } fragment User on User { id avatarUrl name username webUrl webPath }",&item,
        json!({"workItem":{"id":wi,"features":{"participants":{"type":"PARTICIPANTS","participants":{"count":1,"nodes":[owner]}}}}}));
    let first = json!({"fullPath":ui.path,"iid":iid,"pageSize":1,"sort":"CREATED_ASC"});
    read("query workItemNotesByIid( $fullPath: ID! $iid: String! $after: String $pageSize: Int $sort:
        WorkItemDiscussionsSort ) { namespace(fullPath: $fullPath) { id workItem(iid: $iid) { id iid namespace
        { id } features { notes { type discussions(first: $pageSize after: $after filter: ALL_NOTES sort:
        $sort) { pageInfo { ...PageInfo } nodes { id resolved resolvable resolvedBy { id name } userPermissions
        { resolveNote } notes { nodes { ...WorkItemNote } } } } } } } } } fragment PageInfo on PageInfo {
        hasNextPage hasPreviousPage startCursor endCursor } fragment User on User { id avatarUrl name username
        webUrl webPath } fragment AwardEmojiFragment on AwardEmoji { name user { id name } } fragment
        WorkItemNote on Note { id body bodyHtml system internal imported systemNoteIconName createdAt
        lastEditedAt url authorIsContributor maxAccessLevelOfAuthor externalAuthor lastEditedBy { ...User
        webPath } author { ...User } awardEmoji { nodes { ...AwardEmojiFragment } } userPermissions { adminNote
        awardEmoji } systemNoteMetadata { id } }",&first,
        json!({"workItem":{"id":wi,"iid":iid,"namespace":{"id":ns},"features":{"notes":{"type":"NOTES","discussions":discussion}}}}));

    let global = json!({"id":wi});
    let hidden = json!({"workItem":null});
    let url = format!("{}/-/work_items/{iid}", ui.url);
    check(p,"query workItemDevelopment($id: WorkItemID!) { workItem(id: $id) { id iid namespace { id } features {
        development { ...WorkItemDevelopmentFragment } } } } fragment MergeRequestFragment on MergeRequest { id
        iid title webUrl state mergedAt closedAt sourceBranch reference headPipeline { id detailedStatus { id
        icon text detailsPath } } milestone { ...MilestoneFragment } project { id name path fullPath }
        assignees { nodes { webUrl id name username webPath avatarUrl } } } fragment MilestoneFragment on
        Milestone { expired id title state startDate dueDate webPath projectMilestone } fragment
        WorkItemDevelopmentFragment on WorkItemWidgetDevelopment { type willAutoCloseByMergeRequest
        relatedBranches { nodes { name comparePath } } relatedMergeRequests { nodes { ...MergeRequestFragment }
        } closingMergeRequests { count nodes { id fromMrDescription mergeRequest { ...MergeRequestFragment } }
        } }",&global,
        json!({"workItem":{"id":wi,"iid":iid,"namespace":{"id":ns},"features":{"development":{
            "type":"DEVELOPMENT","relatedMergeRequests":{"nodes":[]},"relatedBranches":{"nodes":[]},
            "willAutoCloseByMergeRequest":false,"closingMergeRequests":{"count":0,"nodes":[]}}}}}),hidden.clone());
    check(p,"query getWorkItemDesignList($id: WorkItemID! $atVersion: DesignManagementVersionID) { workItem(id: $id)
        { id workItemType { id name } features { designs { ...DesignsWidgetFragment } } } } fragment
        DesignsWidgetFragment on WorkItemWidgetDesigns { type designCollection { copyState designs(atVersion:
        $atVersion) { nodes { id event filename notesCount image imageV432x230 description descriptionHtml
        fullPath currentUserTodos(state: pending) { nodes { id } } diffRefs { ...DesignDiffRefs } } } versions
        { nodes { ...VersionListItem } } } } fragment DesignDiffRefs on DiffRefs { baseSha startSha headSha }
        fragment VersionListItem on DesignVersion { id sha createdAt author { id name avatarUrl } }",&global,
        json!({"workItem":{"id":wi,"workItemType":{"id":"gid://gitlab/WorkItems::Type/1","name":"Issue"},
          "features":{"designs":{"type":"DESIGNS","designCollection":{"copyState":"READY","designs":{"nodes":[]},"versions":{"nodes":[]}}}}}}),hidden.clone());
    let hierarchy = |field: &str, nodes: Value| {
        let definitions: Vec<_> = [
            "ASSIGNEES",
            "AWARD_EMOJI",
            "CRM_CONTACTS",
            "CURRENT_USER_TODOS",
            "DESCRIPTION",
            "DESIGNS",
            "DEVELOPMENT",
            "EMAIL_PARTICIPANTS",
            "ERROR_TRACKING",
            "HIERARCHY",
            "LABELS",
            "LINKED_ITEMS",
            "MILESTONE",
            "NOTES",
            "NOTIFICATIONS",
            "PARTICIPANTS",
            "START_AND_DUE_DATE",
            "TIME_TRACKING",
            "LINKED_RESOURCES",
        ]
        .iter()
        .map(|&kind| {
            if kind == "HIERARCHY" {
                json!({"type":kind,(field):{"nodes":nodes}})
            } else {
                json!({"type":kind})
            }
        })
        .collect();
        json!({"workItem":{"id":wi,"workItemType":{"id":"gid://gitlab/WorkItems::Type/1","name":"Issue","widgetDefinitions":definitions}}})
    };
    check(p,"query getAllowedWorkItemChildTypes($id: WorkItemID!) { workItem(id: $id) { id workItemType { id name
        widgetDefinitions { type ... on WorkItemWidgetDefinitionHierarchy { allowedChildTypes { nodes { id name
        } } } } } } }",&global,hierarchy("allowedChildTypes",json!([{"id":"gid://gitlab/WorkItems::Type/5","name":"Task"}])),hidden.clone());
    check(p,"query getAllowedWorkItemParentTypes($id: WorkItemID!) { workItem(id: $id) { id workItemType { id name
        widgetDefinitions { type ... on WorkItemWidgetDefinitionHierarchy { allowedParentTypes { nodes { id
        name } } } } } } }",&global,hierarchy("allowedParentTypes",json!([])),hidden.clone());
    check(p,"query getWorkItemNotificationsById($id: WorkItemID!) { workItem(id: $id) { id iid features {
        notifications { type subscribed } } } }",&global,
        json!({"workItem":{"id":wi,"iid":iid,"features":{"notifications":{"type":"NOTIFICATIONS","subscribed":true}}}}),hidden.clone());
    check(p,"query workItemRelatedItem($id: WorkItemID!) { workItem(id: $id) { id reference(full: true) webUrl
        workItemType { id name } } }",&global,
        json!({"workItem":{"id":wi,"reference":format!("{}#{iid}",ui.path),"webUrl":url,"workItemType":{"id":"gid://gitlab/WorkItems::Type/1","name":"Issue"}}}),hidden.clone());
    check(p,"query boardInheritedParent($id: WorkItemID!) { workItem(id: $id) { ...WorkItemParentFields } } fragment
        WorkItemParentFields on WorkItem { id iid title titleHtml webUrl confidential namespace { id fullPath }
        workItemType { id name iconName } }",&global,
        json!({"workItem":{"id":wi,"iid":iid,"title":p.state["origin"],"titleHtml":p.state["origin"],"webUrl":url,"confidential":false,
          "namespace":{"id":ns,"fullPath":ui.path},"workItemType":{"id":"gid://gitlab/WorkItems::Type/1","name":"Issue","iconName":"work-item-issue"}}}),hidden);
}

#[test]
fn the_title_note_must_link_to_its_own_id() {
    let note = json!({"id":"gid://gitlab/Note/7","systemNoteMetadata":{"id":"gid://gitlab/SystemNoteMetadata/3"},
        "createdAt":"2026-01-01T12:00:00Z","lastEditedAt":"2026-01-01T12:00:00Z","url":"/demo/-/work_items/2#note_7"});
    let mut body = json!({});
    let row = &mut body["data"]["namespace"]["workItem"]["features"]["notes"]["discussions"];
    row["pageInfo"] = page_info();
    row["nodes"] = json!([{"id":format!("gid://gitlab/Discussion/{}", "a".repeat(40)),"notes":{"nodes":[note]}}]);
    let mut valid = body.clone();
    assert!(normalize_note(&mut valid).is_some());
    let path = "/data/namespace/workItem/features/notes/discussions/nodes/0/notes/nodes/0/url";
    assert_eq!(valid.pointer(path).unwrap(), "/demo/-/work_items/2");
    let page = "/data/namespace/workItem/features/notes/discussions/pageInfo";
    for (next, cursor, valid) in [
        (false, json!("opaque"), false),
        (true, Value::Null, false),
        (true, json!(" "), false),
        (true, json!(27), false),
        (true, json!("opaque"), true),
    ] {
        let mut sample = body.clone();
        let info = sample.pointer_mut(page).unwrap();
        info["hasNextPage"] = json!(next);
        info["endCursor"] = cursor;
        assert_eq!(normalize_note(&mut sample).is_some(), valid);
        if valid {
            let info = sample.pointer(page).unwrap();
            assert_eq!(info["hasNextPage"], true);
            assert_eq!(info["endCursor"], Value::Null);
        }
    }
    *body.pointer_mut(path).unwrap() = json!("/demo/-/work_items/2#note_8");
    assert!(normalize_note(&mut body).is_none());
}
