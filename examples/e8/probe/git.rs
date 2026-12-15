use super::Probe;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use sha2::{Digest, Sha256};

fn object_id(value: &Value) -> &str {
    value
        .as_str()
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap_or("0")
}

// Match the independent git for-each-ref digest from tools/e7/git.sh.
fn branches(rows: &Value, expected: &Value) -> bool {
    let Some(rows) = rows.as_array() else {
        return false;
    };
    let mut refs = std::collections::BTreeMap::new();
    for row in rows {
        let (Some(name), Some(sha)) = (row["name"].as_str(), row["commit"]["id"].as_str()) else {
            return false;
        };
        refs.insert(name, sha);
    }
    let mut digest = Sha256::new();
    for (name, sha) in &refs {
        digest.update(format!("{sha}\trefs/heads/{name}\n"));
    }
    rows.len() == 32 && refs.len() == 32 && expected["refs"] == format!("{:x}", digest.finalize())
}

pub(super) fn run(p: &mut Probe) {
    let project = format!("/projects/{}", p.id("git"));
    let repo = format!("{project}/repository");
    let git = p.state["git"].clone();
    let main = object_id(&git["main"]);
    p.check(
        "/projects/:id/repository/branches",
        "reporter",
        &format!("{repo}/branches?per_page=100"),
        |v| branches(v, &git),
    );

    let protected = |v: &Value| {
        v["name"] == "feature-02"
            && v["allow_force_push"] == false
            && v["push_access_levels"][0]["access_level"] == 40
            && v["merge_access_levels"][0]["access_level"] == 40
    };
    p.check(
        "/projects/:id/protected_branches",
        "owner",
        &format!("{project}/protected_branches"),
        |v| {
            v.as_array()
                .is_some_and(|rules| rules.iter().any(protected))
        },
    );
    p.check(
        "/projects/:id/protected_branches/:name",
        "owner",
        &format!("{project}/protected_branches/feature-02"),
        protected,
    );

    let released = |v: &Value| v["name"] == "v1" && v["commit"]["id"] == main;
    p.check(
        "/projects/:id/repository/tags",
        "reporter",
        &format!("{repo}/tags"),
        |v| v.as_array().is_some_and(|tags| tags.iter().any(released)),
    );
    p.check(
        "/projects/:id/repository/tags/:tag_name",
        "reporter",
        &format!("{repo}/tags/v1"),
        released,
    );

    let tip = format!("{repo}/commits/{main}");
    p.check(
        "/projects/:id/repository/commits/:sha",
        "reporter",
        &tip,
        |v| v["id"] == main && v["title"] == "Commit 63" && v["author_name"] == "Benchmark",
    );
    p.check(
        "/projects/:id/repository/commits/:sha/sequence",
        "reporter",
        &format!("{tip}/sequence"),
        |v| v["count"] == 64,
    );
    p.check(
        "/projects/:id/repository/commits/:sha/refs",
        "reporter",
        &format!("{tip}/refs?type=branch"),
        |v| {
            v[0]["name"] == "main"
                && v[0]["type"] == "branch"
                && v.as_array().is_some_and(|rows| rows.len() == 1)
        },
    );
    p.check(
        "/projects/:id/repository/commits/:sha/diff",
        "reporter",
        &format!("{tip}/diff"),
        |v| {
            v[0]["new_path"] == "file-63.bin"
                && v[0]["new_file"] == true
                && v.as_array().is_some_and(|rows| rows.len() == 1)
        },
    );
    // Only feature-01 through feature-04 receive pushes in either round.
    p.check(
        "/projects/:id/repository/merge_base",
        "developer",
        &format!("{repo}/merge_base?refs%5B%5D=feature-05&refs%5B%5D=main"),
        |v| v["title"] == "Commit 58" && v["author_name"] == "Benchmark",
    );
    p.check(
        "/projects/:id/repository/compare",
        "developer",
        &format!("{repo}/compare?from=feature-05&to=main"),
        |v| {
            v["commit"]["id"] == main
                && v["compare_timeout"] == false
                && v["commits"]
                    .as_array()
                    .is_some_and(|commits| commits.len() == 5)
                && v["diffs"].as_array().is_some_and(|diffs| diffs.len() == 5)
        },
    );
    p.check(
        "/projects/:id/repository/contributors",
        "reporter",
        &format!("{repo}/contributors?ref=main"),
        |v| v[0]["name"] == "Benchmark" && v[0]["commits"] == 64,
    );
    p.check(
        "/projects/:id/repository/tree",
        "reporter",
        &format!("{repo}/tree?ref=main&per_page=100"),
        |v| {
            v.as_array().is_some_and(|rows| {
                rows.len() == 64
                    && rows.iter().enumerate().all(|(i, row)| {
                        row["type"] == "blob"
                            && row["path"] == format!("file-{i:02}.bin")
                            && row["mode"] == "100644"
                    })
            })
        },
    );

    let ci = format!("/projects/{}/repository", p.id("ci"));
    let sha = p.state["ci"]["sha"].clone();
    let file = format!("{ci}/files/.gitlab-ci.yml");
    let yaml = include_str!("../../../tools/e7/ci.yml");
    let content = |v: &Value| {
        v["encoding"] == "base64"
            && v["size"] == yaml.len()
            && v["content"] == STANDARD.encode(yaml)
    };
    let meta = p.check(
        "/projects/:id/repository/files/:file_path",
        "owner",
        &format!("{file}?ref=main"),
        |v| {
            v["file_path"] == ".gitlab-ci.yml"
                && v["commit_id"] == sha
                && content(v)
                && v["content_sha256"] == format!("{:x}", Sha256::digest(yaml))
        },
    );
    p.check(
        "/projects/:id/repository/files/:file_path/raw",
        "owner",
        &format!("{file}/raw?ref=main"),
        |v| v.as_str() == Some(yaml),
    );
    let blob = object_id(&meta["blob_id"]);
    p.check(
        "/projects/:id/repository/blobs/:sha",
        "owner",
        &format!("{ci}/blobs/{blob}"),
        |v| v["sha"] == blob && content(v),
    );
}
