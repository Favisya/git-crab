use super::{Probe, empty, issue_counts, project_label};
use serde_json::{Value, json};

pub(super) fn run(p: &mut Probe) {
    let state = p.state.clone();
    let label = project_label(&state);
    collections(p, label, &state);
    pending_group(p, label);
    let git = p.id("git");
    let ui = p.id("ui");
    let path = format!("/projects/{git}");
    p.check(
        "/projects/:id/notification_settings",
        "reporter",
        &format!("{path}/notification_settings"),
        |v| v == &json!({"level":"global"}),
    );
    let expected = ["owner", "developer", "reporter"].map(|role| p.creds[role]["username"].clone());
    let id = p.creds["reporter"]["id"].as_u64().unwrap_or_default();
    let members = |list: &Value| {
        list.as_array().is_some_and(|rows| {
            rows.len() == 3
                && expected.iter().zip([50, 30, 20]).all(|(name, level)| {
                    rows.iter()
                        .any(|r| r["username"] == *name && r["access_level"] == level)
                })
        })
    };
    let reporter =
        |r: &Value| r["id"] == id && r["username"] == expected[2] && r["access_level"] == 20;
    p.check(
        "/projects/:id/members",
        "owner",
        &format!("{path}/members"),
        members,
    );
    p.check(
        "/projects/:id/members/all",
        "reporter",
        &format!("{path}/members/all"),
        members,
    );
    p.check(
        "/projects/:id/members/:user_id",
        "owner",
        &format!("{path}/members/{id}"),
        reporter,
    );
    p.check(
        "/projects/:id/members/all/:user_id",
        "developer",
        &format!("{path}/members/all/{id}"),
        reporter,
    );
    p.check(
        "/projects/:id/users",
        "developer",
        &format!("{path}/users"),
        |v| {
            v.as_array().is_some_and(|users| {
                users.len() == 3
                    && expected
                        .iter()
                        .all(|name| users.iter().any(|r| r["username"] == *name))
            })
        },
    );
    let hook = |v: &Value| v["issues_events"] == true && v["url"] == "http://127.0.0.1:39623/issue";
    let hooks = p.check(
        "/projects/:id/hooks",
        "owner",
        &format!("{path}/hooks"),
        |v| v.as_array().is_some_and(|a| a.len() == 1 && hook(&a[0])),
    );
    let id = hooks[0]["id"].as_u64().unwrap_or_default();
    p.check(
        "/projects/:id/hooks/:hook_id",
        "owner",
        &format!("{path}/hooks/{id}"),
        |v| v["id"] == id && hook(v),
    );
    p.check(
        "/projects/:id/integrations",
        "owner",
        &format!("/projects/{ui}/integrations"),
        |v| {
            v.as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|r| r["slug"] == "external-wiki" && r["active"] == true)
            })
        },
    );
    let project_identity = |v: &Value| v["id"] == git && v["path"] == format!("{label}-git");
    p.check(
        "/projects/:id/export",
        "owner",
        &format!("{path}/export"),
        |v| project_identity(v) && v["export_status"] == "none",
    );
    p.check_empty_lists(
        "owner",
        "/projects/:id",
        &path,
        &[
            "access_tokens",
            "deploy_keys",
            "forks",
            "invitations",
            "labels",
            "milestones",
            "protected_tags",
            "runners",
        ],
    );
    p.check(
        "/projects/:id/templates/:type",
        "owner",
        &format!("{path}/templates/issues"),
        empty,
    );

    let uploads = p.check(
        "/projects/:id/uploads",
        "owner",
        &format!("{path}/uploads"),
        |v| {
            v.as_array().is_some_and(|files| {
                files.len() == if state["events"] == 88 { 2 } else { 1 }
                    && files.iter().all(|f| {
                        f["id"].as_u64().is_some_and(|id| id > 0)
                            && f["filename"] == "attachment.txt"
                            && f["size"] == 17
                            && f["uploaded_by"]["username"] == expected[0]
                    })
            })
        },
    );
    let attachment = uploads[0]["id"].as_u64().unwrap_or_default();
    p.check(
        "/projects/:id/uploads/:upload_id",
        "owner",
        &format!("{path}/uploads/{attachment}"),
        |v| attachment > 0 && v == "attachment bytes\n",
    );
    let title = if state["events"] == 88 {
        "Review-b"
    } else {
        "Review"
    };
    p.check(
        "/projects/:id/events",
        "owner",
        &format!("{path}/events?per_page=100"),
        |v| {
            v.as_array().is_some_and(|events| {
                events.iter().any(|e| {
                    e["project_id"] == git
                        && e["target_type"] == "MergeRequest"
                        && e["action_name"] == "opened"
                        && e["target_title"] == title
                        && e["author"]["username"] == expected[1]
                })
            })
        },
    );
    p.check(
        "/projects/:id/import",
        "owner",
        &format!("{path}/import"),
        |v| {
            project_identity(v)
                && v.get("import_error") == Some(&Value::Null)
                && (v["import_status"] == "none"
                    || (state["events"] == 88 && v["import_status"] == "finished"))
        },
    );
    p.check(
        "/projects/:id/services",
        "owner",
        &format!("/projects/{ui}/services"),
        |v| {
            v.as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|r| r["slug"] == "external-wiki" && r["active"] == true)
            })
        },
    );
    p.check(
        "/projects/:id/services/:slug",
        "owner",
        &format!("/projects/{ui}/services/external-wiki"),
        |v| v["slug"] == "external-wiki" && v["active"] == true,
    );
}

fn collections(p: &mut Probe, label: &str, state: &Value) {
    let projects = &state["projects"];
    p.check(
        "/projects",
        "owner",
        &format!("/projects?search={label}"),
        |v| {
            v.as_array().is_some_and(|rows| {
                rows.len() == 4
                    && ["ui", "ci", "git", "registry"].iter().all(|&name| {
                        rows.iter().any(|row| {
                            row["id"] == projects[name]
                                && row["visibility"] == "private"
                                && row["path"] == format!("{label}-{name}")
                        })
                    })
            })
        },
    );
    let replay = state["events"] == 88;
    let count = if replay { 4 } else { 3 };
    let query = format!("scope=all&search={label}");
    p.check("/issues", "owner", &format!("/issues?{query}"), |v| {
        v.as_array().is_some_and(|rows| {
            let has = |project: &str, title: &Value| {
                rows.iter().any(|row| {
                    row["title"] == *title
                        && row["state"] == "opened"
                        && row["project_id"] == projects[project]
                })
            };
            rows.len() == count
                && has("ui", &state["ui"]["title"])
                && has("ui", &state["origin"])
                && has("git", &Value::String(format!("{label}-delivery")))
                && (!replay || has("git", &Value::String(format!("{label}-delivery-b"))))
        })
    });
    p.check(
        "/issues_statistics",
        "owner",
        &format!("/issues_statistics?{query}"),
        |v| issue_counts(v, count),
    );
}

fn pending_group(p: &mut Probe, label: &str) {
    let name = if p.state["events"] == 88 {
        format!("{label}-team-b")
    } else {
        format!("{label}-team")
    };
    let groups = p.check("/groups", "owner", &format!("/groups?search={name}"), |v| {
        v.as_array().is_some_and(|rows| rows.len() == 1)
            && v[0]["id"].as_u64().is_some_and(|id| {
                id > 0 && v[0]["full_path"] == format!("{name}-deletion_scheduled-{id}")
            })
            && v[0]["visibility"] == "private"
    });
    let id = groups[0]["id"].as_u64().unwrap_or_default();
    p.check(
        "/groups/:id/notification_settings",
        "owner",
        &format!("/groups/{id}/notification_settings"),
        |v| id > 0 && v == &json!({"level":"global"}),
    );
    let namespace = |row: &Value| {
        id > 0
            && row["kind"] == "group"
            && row["id"] == id
            && row["full_path"] == groups[0]["full_path"]
    };
    p.check(
        "/namespaces",
        "owner",
        &format!("/namespaces?search={name}"),
        |v| {
            v.as_array()
                .is_some_and(|rows| rows.len() == 1 && namespace(&rows[0]))
        },
    );
    p.check(
        "/namespaces/:id",
        "owner",
        &format!("/namespaces/{id}"),
        namespace,
    );
    p.check_empty_lists(
        "owner",
        "/groups/:id",
        &format!("/groups/{id}"),
        &[
            "access_tokens",
            "-/work_items",
            "boards",
            "issues",
            "labels",
            "merge_requests",
            "milestones",
            "packages",
        ],
    );
    // CE forbids even an Owner from reading integrations after scheduling
    // deletion. An empty successful response would hide the access mismatch.
    p.check(
        "/groups/:id/integrations",
        "owner",
        &format!("/groups/{id}/integrations"),
        |v| v["message"] == "403 Forbidden",
    );
    // The restored group from round A can be another valid destination in B.
    // A group cannot be its own destination in either round.
    p.check(
        "/groups/:id/transfer_locations",
        "owner",
        &format!("/groups/{id}/transfer_locations?search={name}"),
        empty,
    );
    p.check(
        "/groups/:id/issues_statistics",
        "owner",
        &format!("/groups/{id}/issues_statistics"),
        |v| issue_counts(v, 0),
    );
}
