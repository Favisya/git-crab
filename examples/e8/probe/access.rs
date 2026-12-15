use super::Probe;
use serde_json::Value;

pub(super) fn run(p: &mut Probe) {
    let git = p.id("git");
    let ui = p.id("ui");
    let path = format!("/projects/{git}");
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
    p.check(
        "/projects/:id/export",
        "owner",
        &format!("{path}/export"),
        |v| v["export_status"] == "none",
    );
}
