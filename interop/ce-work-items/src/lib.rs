//! Scoped CE work-item updates executed through the caller's PostgreSQL transaction.
use std::ffi::c_int;

const COLUMNS: [&str; 15] = [
    "title",
    "title_html",
    "cached_markdown_version",
    "updated_at",
    "updated_by_id",
    "lock_version",
    "description",
    "description_html",
    "last_edited_at",
    "last_edited_by_id",
    "state_id",
    "closed_at",
    "closed_by_id",
    "confidential",
    "discussion_locked",
];
const TITLE: u32 = 1;
const VERSION: u32 = 1 << 5;
const DESCRIPTION: u32 = 1 << 6;
const STATE: u32 = 1 << 10;
const CONFIDENTIALITY: u32 = 1 << 13;
const DISCUSSION_LOCK: u32 = 1 << 14;
const MERGE_REQUEST_DRAFT: u32 = 1 << 10;
const MERGE_REQUEST_DISCUSSION_LOCK: u32 = 1 << 11;
const MERGE_REQUEST_MILESTONE: u32 = 1 << 12;
const MERGE_REQUEST_SUBSCRIPTION_REQUIRED: u32 = 0b1_1111;
const MERGE_REQUEST_SUBSCRIPTION_INSERT_COLUMNS: [&str; 7] = [
    "user_id",
    "subscribable_id",
    "subscribable_type",
    "project_id",
    "subscribed",
    "created_at",
    "updated_at",
];
const MERGE_REQUEST_SUBSCRIPTION_UPDATE_COLUMNS: [&str; 2] = ["subscribed", "updated_at"];
const MERGE_REQUEST_ASSIGNEE_COLUMNS: [&str; 4] =
    ["merge_request_id", "user_id", "project_id", "created_at"];
const MERGE_REQUEST_ASSIGNEE_REQUIRED: u32 = 0b111;
const MERGE_REQUEST_REVIEWER_COLUMNS: [&str; 5] = [
    "merge_request_id",
    "user_id",
    "project_id",
    "created_at",
    "updated_at",
];
const MERGE_REQUEST_REVIEWER_REQUIRED: u32 = 0b1111;
const MERGE_REQUEST_PARTICIPANT_SCOPE: &str =
    "EXISTS (SELECT FROM merge_requests WHERE id=$1 AND target_project_id=$3)";
const MERGE_REQUEST_LABEL_COLUMNS: [&str; 6] = [
    "label_id",
    "target_id",
    "target_type",
    "namespace_id",
    "created_at",
    "updated_at",
];
const MERGE_REQUEST_LABEL_REQUIRED: u32 = 0b1111;

const CREATE_COLUMNS: [&str; 17] = [
    "title",
    "description",
    "project_id",
    "namespace_id",
    "author_id",
    "iid",
    "work_item_type_id",
    "created_at",
    "updated_at",
    "namespace_traversal_ids",
    "title_html",
    "description_html",
    "cached_markdown_version",
    "confidential",
    "state_id",
    "lock_version",
    "updated_by_id",
];
// Title, project, namespace, author, IID, and work-item type are required.
const CREATE_REQUIRED: u32 = 0b111_1101;

const MERGE_REQUEST_CREATE_COLUMNS: [&str; 21] = [
    "source_branch",
    "target_branch",
    "source_project_id",
    "target_project_id",
    "author_id",
    "iid",
    "title",
    "description",
    "created_at",
    "updated_at",
    "title_html",
    "description_html",
    "cached_markdown_version",
    "updated_by_id",
    "state_id",
    "lock_version",
    "squash",
    "draft",
    "allow_maintainer_to_push",
    "imported_from",
    "merge_params",
];
const MERGE_REQUEST_CREATE_REQUIRED: u32 = (1 << 7) - 1;

const COMMENT_COLUMNS: [&str; 16] = [
    "note",
    "noteable_type",
    "noteable_id",
    "project_id",
    "author_id",
    "discussion_id",
    "created_at",
    "updated_at",
    "note_html",
    "cached_markdown_version",
    "type",
    "confidential",
    "internal",
    "system",
    "namespace_id",
    "organization_id",
];
// Body, noteable type and ID, project, author, and discussion are required.
const COMMENT_REQUIRED: u32 = (1 << 6) - 1;
const COMMENT_CONFIDENTIAL: u32 = 1 << 11;
const COMMENT_INTERNAL: u32 = 1 << 12;
const INTERNAL_ISSUE_COMMENT: u32 = 1 << 29;
const DIFF_COMMENT_COLUMNS: [&str; 20] = [
    "note",
    "noteable_type",
    "noteable_id",
    "project_id",
    "author_id",
    "discussion_id",
    "type",
    "\"position\"",
    "original_position",
    "line_code",
    "created_at",
    "updated_at",
    "note_html",
    "cached_markdown_version",
    "confidential",
    "internal",
    "system",
    "namespace_id",
    "organization_id",
    "change_position",
];
const DIFF_COMMENT_REQUIRED: u32 = (1 << 9) - 1;
const DIFF_COMMENT_LINE_CODE: u32 = 1 << 9;
// Fiddle passes this mask as a signed C int.
const FILE_DIFF_COMMENT: u32 = 1 << 30;
// Required columns fix the noteable type, ID, and project parameter positions.
const MERGE_REQUEST_COMMENT_SCOPE: &str = "$2::varchar='MergeRequest' AND EXISTS (
    SELECT FROM merge_requests WHERE id=$3 AND target_project_id=$4
)";
const MERGE_REQUEST_DIFF_COMMENT_SCOPE: &str =
    "$2::varchar='MergeRequest' AND $7::varchar='DiffNote'
    AND $8::text IS NOT NULL AND $9::text IS NOT NULL
    AND EXISTS (SELECT FROM merge_requests WHERE id=$3 AND target_project_id=$4)";
const MERGE_REQUEST_NOTE_SCOPE: &str = " AND notes.commit_id IS NULL AND EXISTS (
    SELECT FROM merge_requests WHERE id=notes.noteable_id AND target_project_id=notes.project_id
)";
const COMMENT_UPDATE_COLUMNS: [&str; 6] = [
    "note",
    "note_html",
    "cached_markdown_version",
    "updated_at",
    "last_edited_at",
    "updated_by_id",
];

const DRAFT_COLUMNS: [&str; 7] = [
    "note",
    "merge_request_id",
    "author_id",
    "project_id",
    "note_type",
    "internal",
    "resolve_discussion",
];
const DRAFT_REQUIRED: u32 = (1 << 4) - 1;
const DRAFT_SCOPE: &str = "AND NOT internal AND NOT resolve_discussion
 AND (note_type IS NULL OR note_type IN (0,2)) AND discussion_id IS NULL
 AND \"position\" IS NULL AND original_position IS NULL AND change_position IS NULL
 AND commit_id IS NULL AND line_code IS NULL";

type Write = extern "C" fn(*const u8, usize) -> c_int;

fn assignments(columns: &[&str], mask: u32) -> Vec<String> {
    columns
        .iter()
        .enumerate()
        .filter(|(bit, _)| mask & (1 << bit) != 0)
        .map(|(_, name)| name)
        .enumerate()
        .map(|(index, name)| format!("{name}=${}", index + 1))
        .collect()
}

fn update(mask: u32) -> Option<String> {
    let text = mask & (TITLE | DESCRIPTION) != 0;
    if mask & (TITLE | DESCRIPTION | STATE | CONFIDENTIALITY | DISCUSSION_LOCK) == 0
        || text != (mask & VERSION != 0)
        || mask >> COLUMNS.len() != 0
    {
        return None;
    }
    let assignments = assignments(&COLUMNS, mask);
    let id = assignments.len() + 1;
    let mut query = format!(
        "UPDATE issues SET {} WHERE id=${id} AND project_id=${}",
        assignments.join(", "),
        id + 1
    );
    if text {
        query.push_str(&format!(" AND lock_version=${}", id + 2));
    }
    Some(query)
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_update_work_item(mask: u32, write: Option<Write>) -> c_int {
    let (Some(query), Some(write)) = (update(mask), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

fn update_merge_request_metadata(mask: u32) -> Option<String> {
    let columns = &COLUMNS[..10];
    let text = mask & (TITLE | DESCRIPTION) != 0;
    if !text && mask & (MERGE_REQUEST_DISCUSSION_LOCK | MERGE_REQUEST_MILESTONE) == 0
        || text != (mask & VERSION != 0)
        || mask >> (columns.len() + 3) != 0
        || mask & MERGE_REQUEST_DRAFT != 0 && mask & TITLE == 0
    {
        return None;
    }
    let mut assignments = assignments(columns, mask);
    for (flag, column) in [
        (MERGE_REQUEST_DRAFT, "draft"),
        (MERGE_REQUEST_DISCUSSION_LOCK, "discussion_locked"),
        (MERGE_REQUEST_MILESTONE, "milestone_id"),
    ] {
        if mask & flag != 0 {
            assignments.push(format!("{column}=${}", assignments.len() + 1));
        }
    }
    let id = assignments.len() + 1;
    let mut query = format!(
        "UPDATE merge_requests SET {} WHERE id=${id} AND target_project_id=${}",
        assignments.join(", "),
        id + 1
    );
    if text {
        query.push_str(&format!(" AND lock_version=${}", id + 2));
    }
    Some(query)
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_update_merge_request_metadata(mask: u32, write: Option<Write>) -> c_int {
    let (Some(query), Some(write)) = (update_merge_request_metadata(mask), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

fn update_merge_request_state(mask: u32) -> Option<String> {
    let columns = ["state_id", "updated_at", "merge_error", "merge_jid"];
    if mask & 1 == 0 || mask >> columns.len() != 0 || mask & 0b1100 == 0b1100 {
        return None;
    }
    let assignments = assignments(&columns, mask);
    let id = assignments.len() + 1;
    Some(format!(
        "UPDATE merge_requests SET {} WHERE id=${id} AND target_project_id=${} AND state_id=${}",
        assignments.join(", "),
        id + 1,
        id + 2,
    ))
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_update_merge_request_state(mask: u32, write: Option<Write>) -> c_int {
    let (Some(query), Some(write)) = (update_merge_request_state(mask), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

fn insert(
    table: &str,
    allowed: &[&str],
    required: u32,
    mask: u32,
    predicate: Option<&str>,
) -> Option<String> {
    if mask & required != required || mask >> allowed.len() != 0 {
        return None;
    }
    let columns: Vec<_> = allowed
        .iter()
        .enumerate()
        .filter(|(bit, _)| mask & (1 << bit) != 0)
        .map(|(_, name)| *name)
        .collect();
    let placeholders: Vec<_> = (1..=columns.len())
        .map(|index| format!("${index}"))
        .collect();
    let placeholders = placeholders.join(", ");
    let values = match predicate {
        Some(predicate) => format!("SELECT {placeholders} WHERE {predicate}"),
        None => format!("VALUES ({placeholders})"),
    };
    Some(format!(
        "INSERT INTO {table} ({}) {values} RETURNING id",
        columns.join(", "),
    ))
}

fn insert_merge_request_subscription(mask: u32) -> Option<String> {
    insert(
        "subscriptions",
        &MERGE_REQUEST_SUBSCRIPTION_INSERT_COLUMNS,
        MERGE_REQUEST_SUBSCRIPTION_REQUIRED,
        mask,
        Some(
            "$3::varchar='MergeRequest' AND EXISTS (
                SELECT FROM merge_requests WHERE id=$2 AND target_project_id=$4
            )",
        ),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_create_merge_request_subscription(
    mask: u32,
    write: Option<Write>,
) -> c_int {
    let (Some(query), Some(write)) = (insert_merge_request_subscription(mask), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

fn update_merge_request_subscription(mask: u32) -> Option<String> {
    if mask & 1 == 0 || mask >> MERGE_REQUEST_SUBSCRIPTION_UPDATE_COLUMNS.len() != 0 {
        return None;
    }
    let assignments = assignments(&MERGE_REQUEST_SUBSCRIPTION_UPDATE_COLUMNS, mask);
    let id = assignments.len() + 1;
    Some(format!(
        "UPDATE subscriptions SET {} WHERE id=${id} AND user_id=${} AND subscribable_id=${}
         AND subscribable_type=${} AND project_id=${} AND subscribable_type='MergeRequest'
         AND EXISTS (SELECT FROM merge_requests WHERE id=subscriptions.subscribable_id
         AND target_project_id=subscriptions.project_id)",
        assignments.join(", "),
        id + 1,
        id + 2,
        id + 3,
        id + 4,
    ))
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_update_merge_request_subscription(
    mask: u32,
    write: Option<Write>,
) -> c_int {
    let (Some(query), Some(write)) = (update_merge_request_subscription(mask), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

fn insert_merge_request_assignee(mask: u32) -> Option<String> {
    insert(
        "merge_request_assignees",
        &MERGE_REQUEST_ASSIGNEE_COLUMNS,
        MERGE_REQUEST_ASSIGNEE_REQUIRED,
        mask,
        Some(MERGE_REQUEST_PARTICIPANT_SCOPE),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_create_merge_request_assignee(mask: u32, write: Option<Write>) -> c_int {
    let (Some(query), Some(write)) = (insert_merge_request_assignee(mask), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

fn insert_merge_request_reviewer(mask: u32) -> Option<String> {
    insert(
        "merge_request_reviewers",
        &MERGE_REQUEST_REVIEWER_COLUMNS,
        MERGE_REQUEST_REVIEWER_REQUIRED,
        mask,
        Some(MERGE_REQUEST_PARTICIPANT_SCOPE),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_create_merge_request_reviewer(mask: u32, write: Option<Write>) -> c_int {
    let (Some(query), Some(write)) = (insert_merge_request_reviewer(mask), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_delete_merge_request_assignee(mask: u32, write: Option<Write>) -> c_int {
    delete_merge_request_participant("merge_request_assignees", mask, write)
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_delete_merge_request_reviewer(mask: u32, write: Option<Write>) -> c_int {
    delete_merge_request_participant("merge_request_reviewers", mask, write)
}

fn delete_merge_request_participant(table: &str, mask: u32, write: Option<Write>) -> c_int {
    let Some(write) = write.filter(|_| mask == 0) else {
        return -2;
    };
    let query = format!(
        "DELETE FROM {table}
        WHERE merge_request_id=$1 AND user_id=$2 AND project_id=$3
        AND {MERGE_REQUEST_PARTICIPANT_SCOPE}"
    );
    write(query.as_ptr(), query.len())
}

fn merge_request_label_scope(label_id: &str) -> String {
    format!(
        "$3::varchar='MergeRequest' AND EXISTS (
    SELECT FROM merge_requests mr
    JOIN projects p ON p.id=mr.target_project_id
    JOIN labels l ON l.id={label_id}
    WHERE mr.id=$2 AND p.project_namespace_id=$4
    AND (l.project_id=p.id OR (
        l.type='GroupLabel' AND EXISTS (
            SELECT FROM namespaces project_namespace
            JOIN namespaces parent ON parent.id=project_namespace.parent_id
            JOIN namespaces label_group ON label_group.id=l.group_id AND label_group.type='Group'
            WHERE project_namespace.id=p.project_namespace_id AND project_namespace.type='Project'
            AND parent.id=p.namespace_id AND parent.type='Group'
            AND (label_group.id=parent.id OR label_group.id=ANY(parent.traversal_ids))
        )
    ))
)"
    )
}

fn insert_merge_request_label_link(mask: u32) -> Option<String> {
    insert(
        "label_links",
        &MERGE_REQUEST_LABEL_COLUMNS,
        MERGE_REQUEST_LABEL_REQUIRED,
        mask,
        Some(&merge_request_label_scope("$1")),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_create_merge_request_label_link(mask: u32, write: Option<Write>) -> c_int {
    let (Some(query), Some(write)) = (insert_merge_request_label_link(mask), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_delete_merge_request_label_link(mode: u32, write: Option<Write>) -> c_int {
    let Some(write) = write else {
        return -2;
    };
    let (label_filter, scope) = match mode {
        0 => ("label_id=$1", merge_request_label_scope("$1")),
        1 => (
            "label_id=ANY($1::bigint[])",
            format!(
                "NOT EXISTS (SELECT FROM unnest($1::bigint[]) AS selected(label_id) WHERE NOT ({}))",
                merge_request_label_scope("selected.label_id")
            ),
        ),
        _ => return -2,
    };
    let query = format!(
        "DELETE FROM label_links WHERE {label_filter} AND target_id=$2 AND target_type=$3 AND namespace_id=$4
         AND {scope}"
    );
    write(query.as_ptr(), query.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_create_work_item(mask: u32, write: Option<Write>) -> c_int {
    let (Some(query), Some(write)) = (
        insert("issues", &CREATE_COLUMNS, CREATE_REQUIRED, mask, None),
        write,
    ) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

fn insert_merge_request(mask: u32) -> Option<String> {
    insert(
        "merge_requests",
        &MERGE_REQUEST_CREATE_COLUMNS,
        MERGE_REQUEST_CREATE_REQUIRED,
        mask,
        Some(
            "EXISTS (SELECT FROM projects WHERE id=$4) AND ($3::bigint=$4::bigint OR EXISTS (
                SELECT FROM fork_network_members WHERE project_id=$3 AND forked_from_project_id=$4
            ))",
        ),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_create_merge_request(mask: u32, write: Option<Write>) -> c_int {
    let (Some(query), Some(write)) = (insert_merge_request(mask), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_create_work_item_comment(mask: u32, write: Option<Write>) -> c_int {
    let (Some(query), Some(write)) = (
        insert("notes", &COMMENT_COLUMNS, COMMENT_REQUIRED, mask, None),
        write,
    ) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

fn insert_internal_work_item_comment(mask: u32) -> Option<String> {
    let confidential = (mask & (COMMENT_CONFIDENTIAL - 1)).count_ones() + 1;
    let internal = confidential + 1;
    insert(
        "notes",
        &COMMENT_COLUMNS,
        COMMENT_REQUIRED | COMMENT_CONFIDENTIAL | COMMENT_INTERNAL,
        mask,
        Some(&format!(
            "$2::varchar='Issue' AND ${confidential}::boolean IS TRUE AND ${internal}::boolean IS TRUE
             AND EXISTS (SELECT FROM issues WHERE id=$3 AND project_id=$4)"
        )),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_create_internal_work_item_comment(
    mask: u32,
    write: Option<Write>,
) -> c_int {
    let (Some(query), Some(write)) = (insert_internal_work_item_comment(mask), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_create_merge_request_comment(mask: u32, write: Option<Write>) -> c_int {
    let (Some(query), Some(write)) = (
        insert(
            "notes",
            &COMMENT_COLUMNS,
            COMMENT_REQUIRED,
            mask,
            Some(MERGE_REQUEST_COMMENT_SCOPE),
        ),
        write,
    ) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_create_merge_request_draft(mask: u32, write: Option<Write>) -> c_int {
    let query = insert_draft(mask);
    let (Some(query), Some(write)) = (query, write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

fn insert_draft(mask: u32) -> Option<String> {
    insert(
        "draft_notes",
        &DRAFT_COLUMNS,
        DRAFT_REQUIRED,
        mask,
        Some("EXISTS (SELECT FROM merge_requests WHERE id=$2 AND target_project_id=$4)"),
    )
}

fn draft_scope(first: u32) -> String {
    format!(
        "id=${first} AND project_id=${} AND merge_request_id=${} AND author_id=${} {DRAFT_SCOPE}
         AND EXISTS (SELECT FROM merge_requests WHERE id=draft_notes.merge_request_id AND target_project_id=draft_notes.project_id)",
        first + 1, first + 2, first + 3,
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_update_merge_request_draft(mask: u32, write: Option<Write>) -> c_int {
    let Some(write) = write.filter(|_| mask == 1) else {
        return -2;
    };
    let query = format!("UPDATE draft_notes SET note=$1 WHERE {}", draft_scope(2));
    write(query.as_ptr(), query.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_delete_merge_request_draft(mask: u32, write: Option<Write>) -> c_int {
    let Some(write) = write.filter(|_| mask == 0) else {
        return -2;
    };
    let query = format!("DELETE FROM draft_notes WHERE {}", draft_scope(1));
    write(query.as_ptr(), query.len())
}

fn published_draft_note(mask: u32) -> Option<String> {
    let mut columns = COMMENT_COLUMNS.to_vec();
    let review_bit = 1 << columns.len();
    columns.push("review_id");
    let mut predicate = MERGE_REQUEST_COMMENT_SCOPE.to_owned();
    if mask & review_bit != 0 {
        // review_id is always the last bound parameter.
        predicate.push_str(&format!(
            " AND EXISTS (SELECT FROM reviews WHERE id=${} AND project_id=$4 AND merge_request_id=$3 AND author_id=$5)",
            mask.count_ones(),
        ));
    }
    insert("notes", &columns, COMMENT_REQUIRED, mask, Some(&predicate))
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_publish_merge_request_draft_note(mask: u32, write: Option<Write>) -> c_int {
    let (Some(query), Some(write)) = (published_draft_note(mask), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_create_merge_request_diff_comment(
    mask: u32,
    write: Option<Write>,
) -> c_int {
    let (Some(query), Some(write)) = (insert_diff_comment(mask), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

fn insert_diff_comment(mask: u32) -> Option<String> {
    let mut predicate = MERGE_REQUEST_DIFF_COMMENT_SCOPE.to_owned();
    if mask & DIFF_COMMENT_LINE_CODE != 0 {
        predicate.push_str(" AND $10::varchar IS NOT NULL");
    }
    insert(
        "notes",
        &DIFF_COMMENT_COLUMNS,
        DIFF_COMMENT_REQUIRED,
        mask,
        Some(&predicate),
    )
}

enum CommentTarget {
    Issue { internal: bool },
    MergeRequest,
    MergeRequestDiff { file: bool },
}

fn comment_scope(start: usize, target: CommentTarget) -> String {
    const ORDINARY: &str = "(type IS NULL OR type='DiscussionNote')";
    let (noteable, kind, parent) = match target {
        CommentTarget::Issue { internal: true } => (
            "Issue",
            ORDINARY,
            " AND EXISTS (SELECT FROM issues WHERE id=notes.noteable_id AND project_id=notes.project_id)",
        ),
        CommentTarget::Issue { internal: false } => ("Issue", ORDINARY, ""),
        CommentTarget::MergeRequest => ("MergeRequest", ORDINARY, MERGE_REQUEST_NOTE_SCOPE),
        CommentTarget::MergeRequestDiff { file: false } => (
            "MergeRequest",
            "type='DiffNote' AND \"position\" IS NOT NULL AND original_position IS NOT NULL AND line_code IS NOT NULL",
            MERGE_REQUEST_NOTE_SCOPE,
        ),
        CommentTarget::MergeRequestDiff { file: true } => (
            "MergeRequest",
            "type='DiffNote' AND \"position\" IS NOT NULL AND original_position IS NOT NULL AND line_code IS NULL",
            MERGE_REQUEST_NOTE_SCOPE,
        ),
    };
    let visibility = if matches!(target, CommentTarget::Issue { internal: true }) {
        "internal IS TRUE AND confidential IS TRUE"
    } else {
        "NOT internal AND confidential IS NOT TRUE"
    };
    format!(
        "id=${start} AND project_id=${} AND noteable_id=${} AND author_id=${} AND noteable_type='{noteable}' AND {kind} AND NOT system AND {visibility}{parent}",
        start + 1,
        start + 2,
        start + 3
    )
}

fn update_comment(mask: u32, target: CommentTarget) -> Option<String> {
    if mask & 1 == 0 || mask >> COMMENT_UPDATE_COLUMNS.len() != 0 {
        return None;
    }
    let assignments = assignments(&COMMENT_UPDATE_COLUMNS, mask);
    Some(format!(
        "UPDATE notes SET {} WHERE {}",
        assignments.join(", "),
        comment_scope(assignments.len() + 1, target)
    ))
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_update_work_item_comment(mask: u32, write: Option<Write>) -> c_int {
    write_comment_update(
        mask & !INTERNAL_ISSUE_COMMENT,
        write,
        CommentTarget::Issue {
            internal: mask & INTERNAL_ISSUE_COMMENT != 0,
        },
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_update_merge_request_comment(mask: u32, write: Option<Write>) -> c_int {
    write_comment_update(mask, write, CommentTarget::MergeRequest)
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_update_merge_request_diff_comment(
    mask: u32,
    write: Option<Write>,
) -> c_int {
    write_comment_update(
        mask & !FILE_DIFF_COMMENT,
        write,
        CommentTarget::MergeRequestDiff {
            file: mask & FILE_DIFF_COMMENT != 0,
        },
    )
}

fn write_comment_update(mask: u32, write: Option<Write>, target: CommentTarget) -> c_int {
    let (Some(query), Some(write)) = (update_comment(mask, target), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_delete_work_item_comment(mask: u32, write: Option<Write>) -> c_int {
    write_comment_delete(
        mask & !INTERNAL_ISSUE_COMMENT,
        write,
        CommentTarget::Issue {
            internal: mask & INTERNAL_ISSUE_COMMENT != 0,
        },
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_delete_merge_request_comment(mask: u32, write: Option<Write>) -> c_int {
    write_comment_delete(mask, write, CommentTarget::MergeRequest)
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_delete_merge_request_diff_comment(
    mask: u32,
    write: Option<Write>,
) -> c_int {
    write_comment_delete(
        mask & !FILE_DIFF_COMMENT,
        write,
        CommentTarget::MergeRequestDiff {
            file: mask & FILE_DIFF_COMMENT != 0,
        },
    )
}

fn write_comment_delete(mask: u32, write: Option<Write>, target: CommentTarget) -> c_int {
    let Some(write) = write.filter(|_| mask == 0) else {
        return -2;
    };
    let query = format!("DELETE FROM notes WHERE {}", comment_scope(1, target));
    write(query.as_ptr(), query.len())
}

const RESOLVE_DISCUSSION: u32 = 1;
const DIFF_DISCUSSION: u32 = 1 << 1;
const FILE_DISCUSSION: u32 = 1 << 2;

fn update_discussion(mode: u32) -> Option<String> {
    let diff = mode & DIFF_DISCUSSION != 0;
    let file = mode & FILE_DISCUSSION != 0;
    if mode & !(RESOLVE_DISCUSSION | DIFF_DISCUSSION | FILE_DISCUSSION) != 0 || (file && !diff) {
        return None;
    }
    let (note_type, position_scope) = match (diff, file) {
        (_, true) => (
            "DiffNote",
            " AND \"position\" IS NOT NULL AND original_position IS NOT NULL AND line_code IS NULL",
        ),
        (true, false) => ("DiffNote", ""),
        (false, false) => ("DiscussionNote", ""),
    };
    let (assignments, prior_state) = match mode & RESOLVE_DISCUSSION {
        1 => ("resolved_at=$1, resolved_by_id=$6", "resolved_at IS NULL"),
        _ => (
            "resolved_at=NULL, resolved_by_id=NULL",
            "resolved_at IS NOT NULL",
        ),
    };
    Some(format!(
        "UPDATE notes SET updated_at=$1, {assignments}
         WHERE project_id=$2 AND noteable_id=$3 AND discussion_id=$4 AND id=ANY($5::bigint[])
         AND noteable_type='MergeRequest' AND type='{note_type}'
         AND NOT system AND NOT internal AND confidential IS NOT TRUE
         AND {prior_state}{position_scope}{MERGE_REQUEST_NOTE_SCOPE}"
    ))
}

#[unsafe(no_mangle)]
pub extern "C" fn forge_update_merge_request_discussion(mode: u32, write: Option<Write>) -> c_int {
    let (Some(query), Some(write)) = (update_discussion(mode), write) else {
        return -2;
    };
    write(query.as_ptr(), query.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_request_insert_requires_both_project_ids_author_and_iid() {
        let query = insert_merge_request(MERGE_REQUEST_CREATE_REQUIRED | (1 << 7)).unwrap();
        assert!(query.starts_with("INSERT INTO merge_requests (source_branch, target_branch, source_project_id, target_project_id, author_id, iid, title, description)"));
        assert!(query.contains("$3::bigint=$4::bigint OR EXISTS"));
        assert!(query.contains(
            "FROM fork_network_members WHERE project_id=$3 AND forked_from_project_id=$4"
        ));
        for omitted in [2, 3, 4, 5] {
            assert!(
                insert_merge_request(MERGE_REQUEST_CREATE_REQUIRED & !(1 << omitted)).is_none()
            );
        }
        assert!(insert_merge_request(MERGE_REQUEST_CREATE_REQUIRED | (1 << 21)).is_none());
    }

    #[test]
    fn merge_request_text_updates_have_target_and_optimistic_lock() {
        assert_eq!(
            update_merge_request_metadata(TITLE | VERSION | DESCRIPTION).unwrap(),
            "UPDATE merge_requests SET title=$1, lock_version=$2, description=$3 WHERE id=$4 AND target_project_id=$5 AND lock_version=$6"
        );
        assert!(update_merge_request_metadata(TITLE).is_none());
        assert_eq!(
            update_merge_request_metadata(TITLE | VERSION | MERGE_REQUEST_DRAFT).unwrap(),
            "UPDATE merge_requests SET title=$1, lock_version=$2, draft=$3 WHERE id=$4 AND target_project_id=$5 AND lock_version=$6"
        );
        assert!(
            update_merge_request_metadata(VERSION | DESCRIPTION | MERGE_REQUEST_DRAFT).is_none()
        );
        assert_eq!(
            update_merge_request_metadata(MERGE_REQUEST_DISCUSSION_LOCK | (1 << 3)).unwrap(),
            "UPDATE merge_requests SET updated_at=$1, discussion_locked=$2 WHERE id=$3 AND target_project_id=$4"
        );
        assert!(update_merge_request_metadata(VERSION | MERGE_REQUEST_DISCUSSION_LOCK).is_none());
        assert_eq!(
            update_merge_request_metadata(MERGE_REQUEST_MILESTONE | (1 << 3)).unwrap(),
            "UPDATE merge_requests SET updated_at=$1, milestone_id=$2 WHERE id=$3 AND target_project_id=$4"
        );
        assert!(update_merge_request_metadata(VERSION | MERGE_REQUEST_MILESTONE).is_none());
        assert!(update_merge_request_metadata(VERSION | TITLE | (1 << 13)).is_none());
        assert!(update_merge_request_metadata(VERSION).is_none());
    }

    #[test]
    fn merge_request_state_updates_require_the_prior_state_and_target() {
        assert_eq!(
            update_merge_request_state(0b0111).unwrap(),
            "UPDATE merge_requests SET state_id=$1, updated_at=$2, merge_error=$3 WHERE id=$4 AND target_project_id=$5 AND state_id=$6"
        );
        assert_eq!(
            update_merge_request_state(0b1011).unwrap(),
            "UPDATE merge_requests SET state_id=$1, updated_at=$2, merge_jid=$3 WHERE id=$4 AND target_project_id=$5 AND state_id=$6"
        );
        for unsupported in [0b0010, 0b1101, 0b10001] {
            assert!(update_merge_request_state(unsupported).is_none());
        }
    }

    #[test]
    fn merge_request_subscriptions_require_the_owner_project_and_target() {
        let required = MERGE_REQUEST_SUBSCRIPTION_REQUIRED;
        let insert = insert_merge_request_subscription(required).unwrap();
        assert!(insert.contains("SELECT $1, $2, $3, $4, $5 WHERE $3::varchar='MergeRequest'"));
        assert!(insert.contains("WHERE id=$2 AND target_project_id=$4"));
        assert!(insert_merge_request_subscription(required & !1).is_none());
        assert!(insert_merge_request_subscription(required | (1 << 7)).is_none());
        let update = update_merge_request_subscription(0b11).unwrap();
        assert!(update.contains(
            "SET subscribed=$1, updated_at=$2 WHERE id=$3 AND user_id=$4 AND subscribable_id=$5"
        ));
        assert!(update.contains("AND subscribable_type=$6 AND project_id=$7"));
        assert!(update.contains("target_project_id=subscriptions.project_id"));
        assert!(update_merge_request_subscription(0b10).is_none());
        assert!(update_merge_request_subscription(0b101).is_none());
    }

    #[test]
    fn merge_request_assignee_insert_binds_the_validated_user_and_target_project() {
        let required = MERGE_REQUEST_ASSIGNEE_REQUIRED;
        assert_eq!(
            insert_merge_request_assignee(required).unwrap(),
            "INSERT INTO merge_request_assignees (merge_request_id, user_id, project_id) SELECT $1, $2, $3 WHERE EXISTS (SELECT FROM merge_requests WHERE id=$1 AND target_project_id=$3) RETURNING id"
        );
        for invalid in [0b011, 0b101, 0b110, required | (1 << 4)] {
            assert!(insert_merge_request_assignee(invalid).is_none());
        }
    }

    #[test]
    fn merge_request_reviewer_insert_requires_target_project_and_uses_the_initial_state_default() {
        let required = MERGE_REQUEST_REVIEWER_REQUIRED;
        assert_eq!(
            insert_merge_request_reviewer(required | (1 << 4)).unwrap(),
            "INSERT INTO merge_request_reviewers (merge_request_id, user_id, project_id, created_at, updated_at) SELECT $1, $2, $3, $4, $5 WHERE EXISTS (SELECT FROM merge_requests WHERE id=$1 AND target_project_id=$3) RETURNING id"
        );
        for invalid in [0b1110, 0b1101, 0b1011, 0b0111, required | (1 << 5)] {
            assert!(insert_merge_request_reviewer(invalid).is_none());
        }
    }

    #[test]
    fn merge_request_assignee_delete_requires_user_and_target_project() {
        extern "C" fn check_sql(sql: *const u8, len: usize) -> c_int {
            let sql = unsafe { std::slice::from_raw_parts(sql, len) };
            let expected = "DELETE FROM merge_request_assignees
        WHERE merge_request_id=$1 AND user_id=$2 AND project_id=$3
        AND EXISTS (SELECT FROM merge_requests WHERE id=$1 AND target_project_id=$3)";
            c_int::from(sql == expected.as_bytes())
        }

        assert_eq!(forge_delete_merge_request_assignee(0, Some(check_sql)), 1);
        assert_eq!(forge_delete_merge_request_assignee(1, Some(check_sql)), -2);
        assert_eq!(forge_delete_merge_request_assignee(0, None), -2);
    }

    #[test]
    fn merge_request_reviewer_delete_preserves_the_user_and_target_project_scope() {
        extern "C" fn check_sql(sql: *const u8, len: usize) -> c_int {
            let sql = unsafe { std::slice::from_raw_parts(sql, len) };
            let expected = "DELETE FROM merge_request_reviewers
        WHERE merge_request_id=$1 AND user_id=$2 AND project_id=$3
        AND EXISTS (SELECT FROM merge_requests WHERE id=$1 AND target_project_id=$3)";
            c_int::from(sql == expected.as_bytes())
        }

        assert_eq!(forge_delete_merge_request_reviewer(0, Some(check_sql)), 1);
        assert_eq!(forge_delete_merge_request_reviewer(1, Some(check_sql)), -2);
        assert_eq!(forge_delete_merge_request_reviewer(0, None), -2);
    }

    #[test]
    fn merge_request_label_links_bind_the_target_type_project_namespace_and_project_label() {
        let required = MERGE_REQUEST_LABEL_REQUIRED;
        let sql = insert_merge_request_label_link(required | (1 << 4) | (1 << 5)).unwrap();
        assert!(sql.starts_with(
            "INSERT INTO label_links (label_id, target_id, target_type, namespace_id, created_at, updated_at) SELECT $1, $2, $3, $4, $5, $6 WHERE $3::varchar='MergeRequest'"
        ));
        assert!(sql.contains("JOIN projects p ON p.id=mr.target_project_id"));
        assert!(sql.contains("JOIN labels l ON l.id=$1"));
        assert!(sql.contains("l.project_id=p.id OR ("));
        assert!(sql.contains("l.type='GroupLabel' AND EXISTS ("));
        assert!(sql.contains("JOIN namespaces parent ON parent.id=project_namespace.parent_id"));
        assert!(sql.contains(
            "JOIN namespaces label_group ON label_group.id=l.group_id AND label_group.type='Group'"
        ));
        assert!(sql.contains("AND parent.id=p.namespace_id AND parent.type='Group'"));
        assert!(sql.contains(
            "AND (label_group.id=parent.id OR label_group.id=ANY(parent.traversal_ids))"
        ));
        assert!(sql.contains("WHERE mr.id=$2 AND p.project_namespace_id=$4"));
        for invalid in [0b1110, 0b1101, 0b1011, 0b0111, required | (1 << 6)] {
            assert!(insert_merge_request_label_link(invalid).is_none());
        }
    }

    #[test]
    fn deleting_merge_request_project_labels_preserves_the_polymorphic_scope() {
        extern "C" fn check_sql(sql: *const u8, len: usize) -> c_int {
            let sql = unsafe { std::slice::from_raw_parts(sql, len) };
            let expected = format!(
                "DELETE FROM label_links WHERE label_id=$1 AND target_id=$2 AND target_type=$3 AND namespace_id=$4
         AND {}",
                merge_request_label_scope("$1")
            );
            c_int::from(sql == expected.as_bytes())
        }

        assert_eq!(forge_delete_merge_request_label_link(0, Some(check_sql)), 1);
        assert_eq!(
            forge_delete_merge_request_label_link(2, Some(check_sql)),
            -2
        );
        assert_eq!(forge_delete_merge_request_label_link(0, None), -2);
    }

    #[test]
    fn merge_request_bulk_label_deletion_requires_scope_for_every_selected_label() {
        extern "C" fn check_sql(sql: *const u8, len: usize) -> c_int {
            let sql = unsafe { std::slice::from_raw_parts(sql, len) };
            let sql = std::str::from_utf8(sql).unwrap();
            c_int::from(
                sql.starts_with(
                    "DELETE FROM label_links WHERE label_id=ANY($1::bigint[]) AND target_id=$2 AND target_type=$3 AND namespace_id=$4"
                ) && sql.contains(
                    "NOT EXISTS (SELECT FROM unnest($1::bigint[]) AS selected(label_id) WHERE NOT ("
                ) && sql.contains("JOIN labels l ON l.id=selected.label_id"),
            )
        }

        assert_eq!(forge_delete_merge_request_label_link(1, Some(check_sql)), 1);
    }

    #[test]
    fn draft_writes_bind_the_author_and_target_merge_request() {
        let query = insert_draft(DRAFT_REQUIRED | (1 << 4)).unwrap();
        assert!(query.starts_with(
            "INSERT INTO draft_notes (note, merge_request_id, author_id, project_id, note_type)"
        ));
        assert!(query.contains("WHERE id=$2 AND target_project_id=$4"));
        assert!(insert_draft(DRAFT_REQUIRED & !(1 << 2)).is_none());
        assert!(insert_draft(DRAFT_REQUIRED | (1 << 7)).is_none());
        for parameter in [1, 2] {
            let scope = draft_scope(parameter);
            assert!(scope.starts_with(&format!(
                "id=${parameter} AND project_id=${} AND merge_request_id=${} AND author_id=${}",
                parameter + 1,
                parameter + 2,
                parameter + 3
            )));
            assert!(
                scope.contains("discussion_id IS NULL") && scope.contains("\"position\" IS NULL")
            );
        }
        let review = 1 << COMMENT_COLUMNS.len();
        let mask = COMMENT_REQUIRED | review;
        let query = published_draft_note(mask).unwrap();
        assert!(query.contains(&format!(
            "FROM reviews WHERE id=${} AND project_id=$4 AND merge_request_id=$3 AND author_id=$5",
            mask.count_ones()
        )));
        assert!(
            !published_draft_note(COMMENT_REQUIRED)
                .unwrap()
                .contains("FROM reviews")
        );
        assert!(published_draft_note(mask | (review << 1)).is_none());
    }

    #[test]
    fn updates_only_known_columns_and_checks_the_previous_version() {
        let query = update(TITLE | VERSION | (1 << 3)).unwrap();
        assert_eq!(
            query,
            "UPDATE issues SET title=$1, updated_at=$2, lock_version=$3 WHERE id=$4 AND project_id=$5 AND lock_version=$6"
        );
        assert_eq!(
            update(VERSION | DESCRIPTION | (1 << 7)).unwrap(),
            "UPDATE issues SET lock_version=$1, description=$2, description_html=$3 WHERE id=$4 AND project_id=$5 AND lock_version=$6"
        );
        assert_eq!(
            update(STATE | (1 << 11) | (1 << 12)).unwrap(),
            "UPDATE issues SET state_id=$1, closed_at=$2, closed_by_id=$3 WHERE id=$4 AND project_id=$5"
        );
        assert_eq!(
            update(CONFIDENTIALITY | (1 << 3)).unwrap(),
            "UPDATE issues SET updated_at=$1, confidential=$2 WHERE id=$3 AND project_id=$4"
        );
        assert_eq!(
            update(DISCUSSION_LOCK | (1 << 3)).unwrap(),
            "UPDATE issues SET updated_at=$1, discussion_locked=$2 WHERE id=$3 AND project_id=$4"
        );
        for invalid in [
            0,
            TITLE,
            VERSION,
            STATE | VERSION,
            CONFIDENTIALITY | VERSION,
            DISCUSSION_LOCK | VERSION,
            VERSION | TITLE | (1 << 15),
            u32::MAX,
        ] {
            assert!(update(invalid).is_none());
        }
    }

    #[test]
    fn returns_a_database_id_and_requires_the_namespace_iid_and_author() {
        assert_eq!(
            insert(
                "issues",
                &CREATE_COLUMNS,
                CREATE_REQUIRED,
                CREATE_REQUIRED | 2,
                None,
            )
            .unwrap(),
            "INSERT INTO issues (title, description, project_id, namespace_id, author_id, iid, work_item_type_id) VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id"
        );
        for mask in [0, CREATE_REQUIRED & !(1 << 5), CREATE_REQUIRED | (1 << 17)] {
            assert!(insert("issues", &CREATE_COLUMNS, CREATE_REQUIRED, mask, None).is_none());
        }
    }

    #[test]
    fn comment_insert_requires_all_scoping_fields_and_uses_bound_parameters() {
        assert_eq!(
            insert(
                "notes",
                &COMMENT_COLUMNS,
                COMMENT_REQUIRED,
                COMMENT_REQUIRED,
                None,
            )
            .unwrap(),
            "INSERT INTO notes (note, noteable_type, noteable_id, project_id, author_id, discussion_id) VALUES ($1, $2, $3, $4, $5, $6) RETURNING id"
        );
        for mask in [COMMENT_REQUIRED & !(1 << 2), COMMENT_REQUIRED | (1 << 16)] {
            assert!(insert("notes", &COMMENT_COLUMNS, COMMENT_REQUIRED, mask, None).is_none());
        }
    }

    #[test]
    fn merge_request_comment_checks_the_target_project_before_insert() {
        let query = insert(
            "notes",
            &COMMENT_COLUMNS,
            COMMENT_REQUIRED,
            COMMENT_REQUIRED | (1 << 10),
            Some(MERGE_REQUEST_COMMENT_SCOPE),
        )
        .unwrap();
        assert!(query.contains("type) SELECT $1, $2, $3, $4, $5, $6, $7"));
        assert!(query.contains("$2::varchar='MergeRequest'"));
        assert!(query.contains("FROM merge_requests WHERE id=$3 AND target_project_id=$4"));
    }

    #[test]
    fn diff_comment_binds_both_positions_and_requires_the_target_project() {
        let query = insert_diff_comment(DIFF_COMMENT_REQUIRED | DIFF_COMMENT_LINE_CODE).unwrap();
        assert!(query.contains("type, \"position\", original_position, line_code)"));
        assert!(query.contains("$10::varchar IS NOT NULL"));
        assert!(query.contains("$7::varchar='DiffNote'"));
        assert!(query.contains("$8::text IS NOT NULL AND $9::text IS NOT NULL"));
        assert!(query.contains("WHERE id=$3 AND target_project_id=$4"));
        assert!(query.ends_with("RETURNING id"));
        let file = insert_diff_comment(DIFF_COMMENT_REQUIRED).unwrap();
        assert!(file.contains("type, \"position\", original_position) SELECT"));
        assert!(!file.contains("$10"));
        assert!(file.contains(MERGE_REQUEST_DIFF_COMMENT_SCOPE));
        for mask in [
            COMMENT_REQUIRED,
            DIFF_COMMENT_REQUIRED & !(1 << 8),
            u32::MAX,
        ] {
            assert!(
                insert(
                    "notes",
                    &DIFF_COMMENT_COLUMNS,
                    DIFF_COMMENT_REQUIRED,
                    mask,
                    None
                )
                .is_none()
            );
        }
    }

    #[test]
    fn internal_work_item_comments_require_both_visibility_flags() {
        let required = COMMENT_REQUIRED | COMMENT_CONFIDENTIAL | COMMENT_INTERNAL;
        let query = insert_internal_work_item_comment(required | (1 << 6)).unwrap();
        assert!(query.contains("discussion_id, created_at, confidential, internal"));
        assert!(
            query.contains("$2::varchar='Issue' AND $8::boolean IS TRUE AND $9::boolean IS TRUE")
        );
        assert!(query.contains("SELECT FROM issues WHERE id=$3 AND project_id=$4"));
        assert!(insert_internal_work_item_comment(required & !COMMENT_INTERNAL).is_none());
        assert!(insert_internal_work_item_comment(required & !COMMENT_CONFIDENTIAL).is_none());
    }

    #[test]
    fn comment_update_scopes_all_binds_and_rejects_non_body_updates() {
        let query = update_comment(1 | (1 << 4), CommentTarget::Issue { internal: false }).unwrap();
        assert_eq!(
            query,
            "UPDATE notes SET note=$1, last_edited_at=$2 WHERE id=$3 AND project_id=$4 AND noteable_id=$5 AND author_id=$6 AND noteable_type='Issue' AND (type IS NULL OR type='DiscussionNote') AND NOT system AND NOT internal AND confidential IS NOT TRUE"
        );
        assert!(update_comment(1 << 4, CommentTarget::Issue { internal: false }).is_none());
        assert!(update_comment(1 | (1 << 6), CommentTarget::Issue { internal: false }).is_none());
        assert_eq!(forge_delete_work_item_comment(1, None), -2);
    }

    #[test]
    fn internal_comment_mutations_preserve_visibility_and_scope() {
        let query = update_comment(1, CommentTarget::Issue { internal: true }).unwrap();
        assert!(query.starts_with("UPDATE notes SET note=$1 WHERE id=$2"));
        let deletion_scope = comment_scope(1, CommentTarget::Issue { internal: true });
        for statement in [&query, &deletion_scope] {
            assert!(
                statement.contains("AND NOT system AND internal IS TRUE AND confidential IS TRUE")
            );
            assert!(statement.contains("noteable_type='Issue'"));
            assert!(statement.contains(
                "SELECT FROM issues WHERE id=notes.noteable_id AND project_id=notes.project_id"
            ));
        }
    }

    #[test]
    fn merge_request_comments_keep_note_and_parent_checks_on_update_and_delete() {
        let update = update_comment(1, CommentTarget::MergeRequest).unwrap();
        let delete_scope = comment_scope(1, CommentTarget::MergeRequest);
        assert!(update.contains(
            "SET note=$1 WHERE id=$2 AND project_id=$3 AND noteable_id=$4 AND author_id=$5"
        ));
        assert!(
            delete_scope.starts_with("id=$1 AND project_id=$2 AND noteable_id=$3 AND author_id=$4")
        );
        for query in [&update, &delete_scope] {
            assert!(query.contains("noteable_type='MergeRequest'"));
            assert!(query.contains("AND NOT system AND NOT internal AND confidential IS NOT TRUE"));
            assert!(query.contains("notes.commit_id IS NULL"));
            assert!(
                query.contains("WHERE id=notes.noteable_id AND target_project_id=notes.project_id")
            );
        }
        assert_eq!(forge_delete_merge_request_comment(1, None), -2);
    }

    #[test]
    fn resolution_updates_only_matching_discussion_notes_in_the_prior_state() {
        let resolve = update_discussion(1).unwrap();
        let reopen = update_discussion(0).unwrap();
        assert!(resolve.contains("resolved_at=$1, resolved_by_id=$6"));
        assert!(resolve.contains("AND resolved_at IS NULL"));
        assert!(reopen.contains("resolved_at=NULL, resolved_by_id=NULL"));
        assert!(reopen.contains("AND resolved_at IS NOT NULL"));
        let diff_resolve = update_discussion(DIFF_DISCUSSION | RESOLVE_DISCUSSION).unwrap();
        let diff_reopen = update_discussion(DIFF_DISCUSSION).unwrap();
        assert_eq!(
            diff_resolve,
            resolve.replace("'DiscussionNote'", "'DiffNote'")
        );
        assert_eq!(
            diff_reopen,
            reopen.replace("'DiscussionNote'", "'DiffNote'")
        );
        for query in [resolve, reopen, diff_resolve, diff_reopen] {
            assert!(query.contains(
                "project_id=$2 AND noteable_id=$3 AND discussion_id=$4 AND id=ANY($5::bigint[])"
            ));
            assert!(query.contains("noteable_type='MergeRequest' AND type="));
            assert!(query.contains("AND NOT system AND NOT internal AND confidential IS NOT TRUE"));
            assert!(query.contains(MERGE_REQUEST_NOTE_SCOPE));
            assert!(!query.contains("resolved_by_push"));
        }
        for mode in [
            DIFF_DISCUSSION | FILE_DISCUSSION,
            DIFF_DISCUSSION | FILE_DISCUSSION | RESOLVE_DISCUSSION,
        ] {
            let query = update_discussion(mode).unwrap();
            assert!(query.contains("type='DiffNote'"));
            assert!(query.contains(
                "\"position\" IS NOT NULL AND original_position IS NOT NULL AND line_code IS NULL"
            ));
            assert!(query.contains(MERGE_REQUEST_NOTE_SCOPE));
        }
        assert!(update_discussion(FILE_DISCUSSION).is_none());
        assert!(update_discussion(8).is_none());
    }

    #[test]
    fn diff_comment_mutations_require_the_original_owner_and_do_not_update_the_position() {
        let update = update_comment(1, CommentTarget::MergeRequestDiff { file: false }).unwrap();
        let delete = comment_scope(1, CommentTarget::MergeRequestDiff { file: false });
        assert!(update.starts_with("UPDATE notes SET note=$1 WHERE id=$2 AND project_id=$3 AND noteable_id=$4 AND author_id=$5"));
        assert!(delete.starts_with("id=$1 AND project_id=$2 AND noteable_id=$3 AND author_id=$4"));
        for query in [update, delete] {
            assert!(query.contains("noteable_type='MergeRequest' AND type='DiffNote'"));
            assert!(query.contains("\"position\" IS NOT NULL AND original_position IS NOT NULL AND line_code IS NOT NULL"));
            assert!(query.contains(MERGE_REQUEST_NOTE_SCOPE));
        }
        let file = update_comment(1, CommentTarget::MergeRequestDiff { file: true }).unwrap();
        assert!(file.contains(
            "\"position\" IS NOT NULL AND original_position IS NOT NULL AND line_code IS NULL"
        ));
        assert!(file.contains(MERGE_REQUEST_NOTE_SCOPE));
        assert!(
            update_comment(
                1 | (1 << COMMENT_UPDATE_COLUMNS.len()),
                CommentTarget::MergeRequestDiff { file: true }
            )
            .is_none()
        );
    }
}
