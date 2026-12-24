use super::{deploy_keys::api, paired::with_project, request};
use serde_json::{Value, json};
use tempfile::NamedTempFile;

fn me(base: &str, owner: &NamedTempFile) -> Value {
    api(base, "/api/v4/user", owner, "GET", None, 200)
}

fn anonymous(base: &str, path: &str) -> Value {
    let (status, body) = request(base, path, &[]);
    assert_eq!(status, 200);
    serde_json::from_str(&body).unwrap()
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn personal_projects_by_id_or_username_respect_visibility() {
    with_project(json!({"visibility":"public"}), |base, owner, _, project| {
        let user = me(base, owner);
        let id = user["id"].to_string();
        let name = project["name"].as_str().unwrap();
        for key in [id.as_str(), user["username"].as_str().unwrap()] {
            let path = format!("/api/v4/users/{key}/projects?search={name}");
            assert_eq!(anonymous(base, &path)[0]["id"], project["id"]);
            assert_eq!(
                api(base, &path, owner, "GET", None, 200)[0]["id"],
                project["id"]
            );
            assert_eq!(anonymous(base, &format!("{path}-missing")), json!([]));
        }
    });
    with_project(
        json!({"visibility":"private"}),
        |base, owner, _, project| {
            let path = format!(
                "/api/v4/users/{}/projects?search={}",
                me(base, owner)["id"],
                project["name"].as_str().unwrap()
            );
            assert_eq!(anonymous(base, &path), json!([]));
        },
    );
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn starred_projects_follow_star_and_unstar() {
    with_project(json!({"visibility":"public"}), |base, owner, _, project| {
        let user = me(base, owner);
        let scope = format!("/api/v4/projects/{}", project["id"]);
        let saved = |key: &str| {
            anonymous(
                base,
                &format!(
                    "/api/v4/users/{key}/starred_projects?search={}",
                    project["name"].as_str().unwrap()
                ),
            )
        };
        let id = user["id"].to_string();
        assert_eq!(saved(&id), json!([]));
        api(
            base,
            &format!("{scope}/star"),
            owner,
            "POST",
            Some(json!({})),
            201,
        );
        assert_eq!(saved(&id)[0]["id"], project["id"]);
        assert_eq!(
            saved(user["username"].as_str().unwrap())[0]["id"],
            project["id"]
        );
        api(
            base,
            &format!("{scope}/unstar"),
            owner,
            "POST",
            Some(json!({})),
            201,
        );
        assert_eq!(saved(&id), json!([]));
    })
}
