use super::{Probe, empty};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Read;

const CI_YAML: &str = include_str!("../../../tools/e7/ci.yml");

// tools/e7/ci.sh fixes the tree, author, timestamps and message. A replay of
// the original API-only checkpoint has a different commit and no push rule.
pub(super) fn config(state: &Value) -> String {
    if state["ci"]["sha"] == "ddc39b8cd0bb586479cfcbc4f061f32d89c7780f"
        && state["supplemental"].get("standalone_push").is_none()
    {
        CI_YAML
            .split_inclusive('\n')
            .filter(|line| !line.contains("e8-proof-"))
            .collect()
    } else {
        CI_YAML.to_owned()
    }
}

// Inspect the path-filtered archive in memory. An unfiltered archive, even one
// containing a matching file, must not pass the comparison.
pub(super) fn archived_config(body: &[u8]) -> Option<Value> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(body).take(16_384));
    let mut result = None;
    for entry in archive.entries().ok()? {
        let mut entry = entry.ok()?;
        let kind = entry.header().entry_type();
        if kind.is_dir() || kind.is_pax_global_extensions() {
            continue;
        }
        if result.is_some()
            || !kind.is_file()
            || !entry.path().ok()?.ends_with(".gitlab-ci.yml")
            || entry.size() > CI_YAML.len() as u64
        {
            return None;
        }
        let mut yaml = String::new();
        entry.read_to_string(&mut yaml).ok()?;
        result = Some(Value::String(yaml));
    }
    result
}

#[test]
fn archive_contains_just_the_selected_file() {
    use flate2::{Compression, write::GzEncoder};
    use tar::{Builder, EntryType, Header};
    let archive = |extra: bool| {
        let mut tar = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        let mut append = |name, kind, contents: &str| {
            let mut header = Header::new_gnu();
            header.set_entry_type(kind);
            header.set_size(contents.len() as u64);
            tar.append_data(&mut header, name, contents.as_bytes())
                .unwrap();
        };
        append(
            "pax_global_header",
            EntryType::XGlobalHeader,
            "11 key=val\n",
        );
        append("repo/.gitlab-ci.yml", EntryType::Regular, CI_YAML);
        if extra {
            append("repo/payload.bin", EntryType::Regular, "unexpected");
        }
        tar.into_inner().unwrap().finish().unwrap()
    };
    assert_eq!(archived_config(&archive(false)).unwrap(), CI_YAML);
    assert!(archived_config(&archive(true)).is_none());
    assert!(archived_config(CI_YAML.as_bytes()).is_none());
}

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
        "/projects/:id/repository/commits/:sha/comments",
        "reporter",
        &format!("{tip}/comments"),
        empty,
    );
    p.check(
        "/projects/:id/repository/commits/:sha/statuses",
        "reporter",
        &format!("{tip}/statuses"),
        empty,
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
    let yaml = config(&p.state);
    let yaml = yaml.as_str();
    p.check(
        "/projects/:id/repository/archive",
        "owner",
        &format!("{ci}/archive?sha=main&path=.gitlab-ci.yml"),
        |v| v == yaml,
    );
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
    p.check(
        "/projects/:id/repository/files/:file_path/blame",
        "owner",
        &format!("{file}/blame?ref=main"),
        |v| {
            v.as_array().is_some_and(|hunks| hunks.len() == 1)
                && v[0]["commit"]["id"] == sha
                && v[0]["lines"]
                    .as_array()
                    .is_some_and(|lines| lines.iter().map(Value::as_str).eq(yaml.lines().map(Some)))
        },
    );
    let blob = object_id(&meta["blob_id"]);
    p.check(
        "/projects/:id/repository/blobs/:sha",
        "owner",
        &format!("{ci}/blobs/{blob}"),
        |v| v["sha"] == blob && content(v),
    );
    p.check(
        "/projects/:id/repository/blobs/:sha/raw",
        "owner",
        &format!("{ci}/blobs/{blob}/raw"),
        |v| blob != "0" && v == yaml,
    );
}
