mod git_http;
pub(super) mod git_ssh;
mod mr_push_options;
mod ref_write;
mod wiki;

use super::{Api, GitAccount, checked};
use serde_json::json;
use std::path::Path;

const PROJECT: &str = "/api/projects/alice/demo";
const MEMBER: &str = "/api/projects/alice/demo/members/reader";
const POLICIES: &str = "/api/projects/alice/demo/protected-branches";

fn create_project(owner: Api<'_>) {
    owner.post("/api/projects", json!({"name": "demo"}));
}

fn set_role(owner: Api<'_>, role: &str) {
    owner.expect("PUT", MEMBER, Some(json!({"role": role})), 204);
}

pub(super) fn revision(account: &GitAccount, work: &Path, reference: &str) -> String {
    String::from_utf8(checked(account.git(work).args(["rev-parse", reference])))
        .unwrap()
        .trim()
        .to_owned()
}

pub(super) fn denied(command: &mut std::process::Command, reason: &str) {
    let output = command.output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && stderr.contains(reason),
        "{command:?}: {stderr}"
    );
}
