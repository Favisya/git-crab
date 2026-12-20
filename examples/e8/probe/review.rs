use super::{Probe, empty, project_label};
use serde_json::Value;

fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn number(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}

fn changed_file(value: &Value) -> bool {
    matches!(rows(value), [file] if file["new_path"] == "file-00.bin"
        && file["old_path"] == "file-00.bin"
        && file["new_file"] == false && file["deleted_file"] == false)
}

fn no_time_logged(v: &Value) -> bool {
    v["time_estimate"] == 0
        && v["total_time_spent"] == 0
        && v.get("human_time_estimate") == Some(&Value::Null)
        && v.get("human_total_time_spent") == Some(&Value::Null)
}

pub(super) fn run(p: &mut Probe) {
    let git = p.id("git");
    let ui = p.id("ui");
    let main = p.state["git"]["main"].clone();
    let owner = p.creds["owner"]["username"].clone();
    let developer = p.creds["developer"]["username"].clone();
    let events = number(&p.state["events"]);
    let rounds = if events == 88 { 2 } else { 1 };

    // The second push workload uses feature-03. Keep checking the original review on feature-01.
    let expected = [("Review", "feature-01"), ("Review-b", "feature-03")];
    let reviews = p.check(
        "/projects/:id/merge_requests",
        "developer",
        &format!("/projects/{git}/merge_requests"),
        |v| {
            rows(v).len() == rounds
                && expected[..rounds].iter().all(|&(title, branch)| {
                    rows(v).iter().any(|r| {
                        r["title"] == title
                            && r["source_branch"] == branch
                            && r["target_branch"] == "main"
                            && r["state"] == "opened"
                            && r["author"]["username"] == developer
                            && number(&r["iid"]) > 0
                    })
                })
        },
    );
    let iid = rows(&reviews)
        .iter()
        .find(|r| r["title"] == "Review")
        .map_or(0, |r| number(&r["iid"]));
    let path = format!("/projects/{git}/merge_requests/{iid}");
    let head = p.lookup(
        "developer",
        &format!("/projects/{git}/repository/branches/feature-01"),
    );
    let sha = &head["commit"]["id"];
    let review = p.check(
        "/projects/:id/merge_requests/:merge_request_iid",
        "developer",
        &path,
        |v| {
            iid > 0
                && v["iid"] == iid
                && v["title"] == "Review"
                && v["state"] == "opened"
                && sha.as_str().is_some_and(|s| s.len() == 40)
                && v["sha"] == *sha
                && v["diff_refs"]["head_sha"] == *sha
                && v["diff_refs"]["start_sha"] == main
        },
    );
    let notes = p.check(
        "/projects/:id/merge_requests/:noteable_id/notes",
        "developer",
        &format!("{path}/notes"),
        |v| {
            rows(v).iter().filter(|n| n["system"] == false).count() == 1
                && rows(v).iter().any(|n| {
                    n["system"] == false
                        && n["body"] == "Please review"
                        && n["author"]["username"] == owner
                        && n["noteable_iid"] == iid
                        && number(&n["id"]) > 0
                })
        },
    );
    let note = rows(&notes)
        .iter()
        .find(|n| n["system"] == false)
        .map_or(0, |n| number(&n["id"]));
    let comment = |n: &Value| {
        note > 0
            && n["id"] == note
            && n["body"] == "Please review"
            && n["author"]["username"] == owner
    };
    let original_comment =
        |d: &Value| d["individual_note"] == true && matches!(rows(&d["notes"]), [n] if comment(n));
    let discussions = p.check(
        "/projects/:id/merge_requests/:noteable_id/discussions",
        "developer",
        &format!("{path}/discussions"),
        |v| rows(v).iter().filter(|d| original_comment(d)).count() == 1,
    );
    let discussion = rows(&discussions)
        .iter()
        .find(|d| original_comment(d))
        .and_then(|d| d["id"].as_str())
        .filter(|s| s.len() == 40 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or("0");
    p.check(
        "/projects/:id/merge_requests/:noteable_id/discussions/:discussion_id",
        "developer",
        &format!("{path}/discussions/{discussion}"),
        |v| v["id"] == discussion && original_comment(v),
    );
    p.check(
        "/projects/:id/merge_requests/:noteable_id/discussions/:discussion_id/notes",
        "developer",
        &format!("{path}/discussions/{discussion}/notes"),
        |v| matches!(rows(v), [n] if comment(n)),
    );
    p.check(
        "/projects/:id/merge_requests/:noteable_id/discussions/:discussion_id/notes/:note_id",
        "developer",
        &format!("{path}/discussions/{discussion}/notes/{note}"),
        comment,
    );
    p.check_empty_lists(
        "developer",
        "/projects/:id/merge_requests/:merge_request_iid",
        &path,
        &["award_emoji", "closes_issues", "pipelines", "reviewers"],
    );
    p.check(
        "/projects/:id/merge_requests/:merge_request_iid/approvals",
        "owner",
        &format!("{path}/approvals"),
        |v| v["approved"] == false && empty(&v["approved_by"]) && v["user_has_approved"] == false,
    );
    p.check(
        "/projects/:id/merge_requests/:merge_request_iid/time_stats",
        "developer",
        &format!("{path}/time_stats"),
        no_time_logged,
    );
    p.check(
        "/projects/:id/merge_requests/:merge_request_iid/participants",
        "reporter",
        &format!("{path}/participants"),
        |v| {
            [&owner, &developer]
                .iter()
                .all(|&user| rows(v).iter().any(|u| u["username"] == *user))
        },
    );
    p.check(
        "/projects/:id/merge_requests/:merge_request_iid/commits",
        "developer",
        &format!("{path}/commits?per_page=100"),
        |v| {
            rows(v).len() == 22
                && rows(v)
                    .iter()
                    .any(|c| c["id"] == *sha && c["title"] == "Push https load 20")
                && rows(v).iter().any(|c| c["title"] == "Push https warm 1")
        },
    );
    p.check(
        "/projects/:id/merge_requests/:merge_request_iid/diffs",
        "developer",
        &format!("{path}/diffs"),
        changed_file,
    );
    p.check(
        "/projects/:id/merge_requests/:merge_request_iid/raw_diffs",
        "developer",
        &format!("{path}/raw_diffs"),
        |v| {
            v.as_str().is_some_and(|text| {
                text.starts_with("diff --git a/file-00.bin b/file-00.bin\n")
                    && text.contains("Binary files a/file-00.bin and b/file-00.bin differ")
                    && text.matches("diff --git ").count() == 1
            })
        },
    );
    p.check(
        "/projects/:id/merge_requests/:merge_request_iid/changes",
        "developer",
        &format!("{path}/changes"),
        |v| v["iid"] == iid && v["sha"] == *sha && changed_file(&v["changes"]),
    );
    let version_matches = |v: &Value| {
        number(&v["id"]) > 0
            && v["merge_request_id"] == review["id"]
            && v["head_commit_sha"] == *sha
            && v["start_commit_sha"] == main
    };
    let versions = p.check(
        "/projects/:id/merge_requests/:merge_request_iid/versions",
        "developer",
        &format!("{path}/versions"),
        |v| matches!(rows(v), [version] if version_matches(version)),
    );
    let version = number(&versions[0]["id"]);
    p.check(
        "/projects/:id/merge_requests/:merge_request_iid/versions/:version_id",
        "developer",
        &format!("{path}/versions/{version}"),
        |v| v["id"] == version && version_matches(v) && changed_file(&v["diffs"]),
    );

    let issue = number(&p.state["work_item"]);
    let item = format!("/projects/{ui}/issues/{issue}");
    p.check_empty_lists(
        "owner",
        "/projects/:id/issues/:issue_iid",
        &item,
        &["award_emoji", "links", "related_merge_requests"],
    );
    p.check(
        "/projects/:id/issues/:issue_iid/time_stats",
        "owner",
        &format!("{item}/time_stats"),
        no_time_logged,
    );
    let marker = p.state["marker"].clone();
    let marker_iid = number(&marker["iid"]);
    let path = format!("/projects/{ui}/issues/{marker_iid}");
    p.check(
        "/projects/:id/issues/:noteable_id/notes",
        "owner",
        &format!("{path}/notes"),
        |v| {
            v.as_array()
                .is_some_and(|notes| notes.iter().all(|n| n["system"] == true))
        },
    );
    p.check(
        "/projects/:id/issues/:noteable_id/discussions",
        "owner",
        &format!("{path}/discussions"),
        |v| {
            v.as_array().is_some_and(|threads| {
                threads
                    .iter()
                    .all(|d| matches!(rows(&d["notes"]), [n] if n["system"] == true))
            })
        },
    );
    let title = p.state["ui"]["title"].clone();
    let origin = p.state["origin"].clone();
    // The namespace endpoint takes the full path. CE only includes the state
    // field when requested, so compare both projections explicitly.
    let namespace = format!(
        "{}%2F{}-ui",
        owner.as_str().unwrap_or_default(),
        project_label(&p.state)
    );
    for (scope, key) in [("projects", ui.to_string()), ("namespaces", namespace)] {
        p.check(
            &format!("/{scope}/:id/-/work_items"),
            "owner",
            &format!("/{scope}/{key}/-/work_items?fields=state"),
            |v| {
                rows(v).len() == 2
                    && [(issue, &title), (marker_iid, &origin)]
                        .iter()
                        .all(|&(iid, expected)| {
                            rows(v).iter().any(|r| {
                                let id = number(&r["id"]);
                                id > 0
                                    && r["global_id"] == format!("gid://gitlab/WorkItem/{id}")
                                    && r["iid"] == iid
                                    && r["title"] == *expected
                                    && r["state"] == "opened"
                            })
                        })
            },
        );
    }
    let history = format!("/projects/{ui}/issues/{issue}/resource_state_events");
    let changes = p.lookup("owner", &format!("{history}?per_page=100"));
    let event = number(&changes[0]["id"]);
    p.check(
        "/projects/:id/issues/:eventable_id/resource_state_events/:event_id",
        "owner",
        &format!("{history}/{event}"),
        |v| {
            event > 0
                && v["id"] == event
                && v["state"] == "closed"
                && v["user"]["username"] == owner
                && rows(&changes).len() as u64 == events
                && v["resource_type"] == "Issue"
                && number(&v["resource_id"]) > 0
                && v["resource_id"] == changes[0]["resource_id"]
        },
    );
    let boards = p.lookup("owner", &format!("/projects/{ui}/boards"));
    let board = rows(&boards)
        .iter()
        .find(|b| b["name"] == "Delivery")
        .map_or(0, |b| number(&b["id"]));
    p.check(
        "/projects/:id/boards/:board_id",
        "owner",
        &format!("/projects/{ui}/boards/{board}"),
        |v| board > 0 && v["id"] == board && v["name"] == "Delivery" && v["lists"].is_array(),
    );
    p.check(
        "/projects/:id/boards/:board_id/lists",
        "owner",
        &format!("/projects/{ui}/boards/{board}/lists"),
        empty,
    );

    let snippets = p.check(
        "/projects/:id/snippets",
        "owner",
        &format!("/projects/{git}/snippets"),
        |v| {
            matches!(rows(v), [s] if s["title"] == "Example" && s["visibility"] == "private"
            && s["author"]["username"] == owner && number(&s["id"]) > 0)
        },
    );
    let snippet = number(&snippets[0]["id"]);
    let path = format!("/projects/{git}/snippets/{snippet}");
    p.check("/projects/:id/snippets/:snippet_id", "owner", &path, |v| {
        snippet > 0
            && v["id"] == snippet
            && v["title"] == "Example"
            && v["visibility"] == "private"
            && v["files"][0]["path"] == "demo.txt"
    });
    p.check(
        "/projects/:id/snippets/:snippet_id/files/:ref/:file_path/raw",
        "owner",
        &format!("{path}/files/main/demo.txt/raw"),
        |v| v == "example",
    );
    let same_snippet = |r: &Value| {
        snippet > 0
            && r["id"] == snippet
            && r["title"] == "Example"
            && r["visibility"] == "private"
            && r["author"]["username"] == owner
            && r["project_id"] == git
    };
    for path in ["/snippets", "/snippets/all"] {
        p.check(
            path,
            "owner",
            path,
            |v| matches!(rows(v),[s] if same_snippet(s)),
        );
    }
    p.check("/snippets/public", "owner", "/snippets/public", empty);
    p.check(
        "/snippets/:id",
        "owner",
        &format!("/snippets/{snippet}"),
        same_snippet,
    );
    p.check(
        "/snippets/:id/raw",
        "owner",
        &format!("/snippets/{snippet}/raw"),
        |v| v == "example",
    );
    p.check(
        "/snippets/:id/files/:ref/:file_path/raw",
        "owner",
        &format!("/snippets/{snippet}/files/main/demo.txt/raw"),
        |v| v == "example",
    );
    p.check(
        "/projects/:id/wikis",
        "reporter",
        &format!("/projects/{git}/wikis?with_content=true"),
        |v| {
            rows(v).len() == rounds
                && [("Guide", "Guide"), ("Guide-b", "Guide b")][..rounds]
                    .iter()
                    .all(|&(slug, title)| {
                        rows(v).iter().any(|page| {
                            page["slug"] == slug
                                && page["title"] == title
                                && page["content"] == "Review steps"
                                && page["format"] == "markdown"
                        })
                    })
        },
    );
    p.check(
        "/projects/:id/releases",
        "reporter",
        &format!("/projects/{git}/releases"),
        |v| {
            rows(v).len() == rounds
                && ["v1", "v2"][..rounds].iter().all(|&tag| {
                    rows(v).iter().any(|release| {
                        release["tag_name"] == tag
                            && release["commit"]["id"] == main
                            && release["description"] == "First"
                    })
                })
        },
    );
    p.check(
        "/projects/:id/releases/:tag_name/assets/links",
        "reporter",
        &format!("/projects/{git}/releases/v1/assets/links"),
        empty,
    );
}
