use super::{Probe, empty};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

// Both tools/e8/reverse/identities.sh and tools/e7/forge.sh seed this address.
pub(super) fn own_settings(path: &str, username: &Value, value: &Value) -> bool {
    let Some(user) = username.as_str().filter(|s| !s.is_empty()) else {
        return false;
    };
    let email = format!("{user}@example.invalid");
    match path {
        "/notification_settings" => {
            value == &json!({"level":"participating","notification_email":email})
        }
        "/user/emails" => {
            value.as_array().is_some_and(|rows| rows.len() == 1)
                && value[0].as_object().is_some_and(|row| row.len() == 3)
                && value[0]["email"] == email
                && value[0]["id"].as_u64().is_some_and(|id| id > 0)
                && value[0]["confirmed_at"]
                    .as_str()
                    .is_some_and(|date| chrono::DateTime::parse_from_rfc3339(date).is_ok())
        }
        _ => false,
    }
}

#[test]
fn self_service_endpoints_only_return_the_callers_address() {
    let reporter = json!("reporter");
    let outsider = json!("outsider");
    let email = "reporter@example.invalid";
    for (path, value) in [
        (
            "/notification_settings",
            json!({"level":"participating","notification_email":email}),
        ),
        (
            "/user/emails",
            json!([{"id":1,"email":email,"confirmed_at":"2026-12-01T00:00:00Z"}]),
        ),
    ] {
        assert!(own_settings(path, &reporter, &value));
        assert!(!own_settings(path, &outsider, &value));
        assert!(!own_settings(path, &reporter, &json!([])));
    }
}

pub(super) fn run(p: &mut Probe) {
    for path in ["/metadata", "/version"] {
        p.check(path, "reporter", path, |v| {
            v["version"] == "19.6.2" && v["revision"] == "1d622aeef06" && v["enterprise"] == false
        });
    }

    // Both viewers look up a third user. Neither should see their private email.
    let name = p.creds["owner"]["username"].clone();
    let username = name.as_str().unwrap_or_default();
    let id = p.creds["owner"]["id"].as_u64().unwrap_or_default();
    let account = |u: &Value| {
        id > 0
            && u["id"] == id
            && u["username"] == name
            && u["state"] == "active"
            && u["email"].is_null()
            && (u["public_email"].is_null() || u["public_email"] == "")
    };
    p.check(
        "/users",
        "reporter",
        &format!("/users?username={username}"),
        |v| {
            v.as_array()
                .is_some_and(|users| users.len() == 1 && account(&users[0]))
        },
    );
    p.check("/users/:id", "reporter", &format!("/users/{id}"), account);
    let unset = |v: &Value| {
        ["emoji", "message", "availability"]
            .iter()
            .all(|&key| v.get(key).is_some_and(Value::is_null))
    };
    p.check(
        "/users/:user_id/status",
        "reporter",
        &format!("/users/{id}/status"),
        unset,
    );
    // Neither viewer has assignments, review requests or a custom status.
    p.check("/user/status", "reporter", "/user/status", unset);
    let reporter = p.creds["reporter"]["username"].clone();
    p.check(
        "/notification_settings",
        "reporter",
        "/notification_settings",
        |v| own_settings("/notification_settings", &reporter, v),
    );
    let emails = p.check("/user/emails", "reporter", "/user/emails", |v| {
        own_settings("/user/emails", &reporter, v)
    });
    let email_id = emails[0]["id"].as_u64().unwrap_or_default();
    p.check(
        "/user/emails/:email_id",
        "reporter",
        &format!("/user/emails/{email_id}"),
        |v| email_id > 0 && v == &emails[0],
    );
    p.check("/todos", "reporter", "/todos", empty);
    p.check("/user_counts", "reporter", "/user_counts", |v| {
        [
            "assigned_issues",
            "assigned_merge_requests",
            "merge_requests",
            "review_requested_merge_requests",
            "todos",
        ]
        .iter()
        .all(|&key| v[key] == 0)
    });

    // SHA-256 of the UTF-8 content returned by the pinned CE template finder.
    for (kind, name, count, digest) in [
        (
            "dockerfiles",
            "Python",
            18,
            "213901716929c08d8dd16789e6ffa34694cce31f03820c86f0fb9c9607a7dcbd",
        ),
        (
            "gitlab_ci_ymls",
            "Rust",
            71,
            "525f2c936fa024c532a6da75af86e63c4f4caee23e2021acca6b743f47c2a332",
        ),
        (
            "gitignores",
            "Ada",
            100,
            "fdc17fd35182ca77a4888c8682f48ba5b57463ca5865b96eb8a652ba15c63664",
        ),
    ] {
        let path = format!("/templates/{kind}");
        p.check(&path, "reporter", &format!("{path}?per_page=100"), |v| {
            v.as_array().is_some_and(|items| {
                items.len() == count && items.iter().any(|t| t["name"] == name && t["key"] == name)
            })
        });
        p.check(
            &format!("{path}/:name"),
            "reporter",
            &format!("{path}/{name}"),
            |v| {
                v["name"] == name
                    && v["content"]
                        .as_str()
                        .is_some_and(|s| format!("{:x}", Sha256::digest(s)) == digest)
            },
        );
    }
}
