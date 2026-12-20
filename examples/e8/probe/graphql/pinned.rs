//! Additional stock CE reads use the catalog's fragment and @client handling.
use super::Probe;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

type Documents = BTreeMap<&'static str, (&'static str, &'static str)>;

fn documents() -> &'static Documents {
    static PINS: OnceLock<Documents> = OnceLock::new();
    PINS.get_or_init(|| {
        serde_json::from_str(include_str!("../../../../tools/e8/project-queries.json")).unwrap()
    })
}

pub(super) fn digest(name: &str) -> Option<&'static str> {
    documents().get(name).map(|row| row.1)
}

fn request(p: &Probe) -> Result<Value> {
    let mut command = Command::new("node");
    if let Ok(ca) = std::env::var("E7_CA") {
        command.env("NODE_EXTRA_CA_CERTS", ca);
    }
    let mut child = command
        .arg("tools/e8/project-queries.cjs")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let input = json!({"state": p.state, "yaml": super::super::git::config(&p.state)});
    serde_json::to_writer(child.stdin.take().unwrap(), &input)?;
    let output = child.wait_with_output()?;
    ensure!(output.status.success(), "CE document client failed");
    Ok(serde_json::from_slice(&output.stdout)?)
}

pub(super) fn run(p: &mut Probe) {
    let observations = p.base.as_ref().map(|_| {
        request(p).unwrap_or_else(|_| {
            eprintln!("Missing pinned CE query observations");
            Value::Null
        })
    });
    for &name in documents().keys() {
        let key = format!("GraphQL {name}");
        assert!(p.results.get(&key).is_none(), "duplicate operation {name}");
        p.results[key] = match &observations {
            Some(rows) => rows[name].clone(),
            None => json!("owner"),
        };
    }
}

#[test]
fn each_document_requires_its_own_digest_and_both_response_checks() {
    let role = json!("owner");
    for &name in documents().keys() {
        let row = super::fixture(name, &role);
        assert!(super::verified(name, &row, &role));
        for key in ["document_sha256", "matched", "outsider_matched", "outsider"] {
            let mut bad = row.clone();
            bad[key] = Value::Null;
            assert!(!super::verified(name, &bad, &role), "{name}: {key}");
        }
    }
}
