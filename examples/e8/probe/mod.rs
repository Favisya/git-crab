//! Exercise the private projects through the client listener. The two requests
//! use different principals but the very same URL, including any query string.
mod access;
mod ci;
mod git;
mod graphql;
mod review;

pub(super) const PROJECT_QUERY: &str = "getPermissions";

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Instant;
use std::{env, fs};

struct Probe {
    base: Option<String>,
    creds: Value,
    state: Value,
    results: Value,
}

// Do not accept a JSON string containing the expected text for a raw file.
fn response_body(path: &str, body: &str) -> Value {
    if path.split('?').next().unwrap().ends_with("/raw") {
        return Value::String(body.to_owned());
    }
    serde_json::from_str(body).unwrap_or_default()
}

#[test]
fn raw_responses_preserve_quotes_and_line_endings() {
    let path = "/projects/1/snippets/2/files/main/demo.txt/raw?ref=main";
    assert_eq!(response_body(path, "example"), "example");
    assert_ne!(response_body(path, "\"example\""), "example");
    assert_ne!(response_body(path, "example\n"), "example");
    assert!(response_body("/projects/1/users", "invalid").is_null());
}

impl Probe {
    fn id(&self, name: &str) -> u64 {
        self.state["projects"][name].as_u64().unwrap_or_default()
    }

    fn request(&self, role: &str, path: &str) -> Result<(u16, Value)> {
        ensure!(
            (path == "/user" || path.starts_with("/projects/"))
                && !path.chars().any(char::is_control),
            "invalid path"
        );
        self.api(role, &format!("/api/v4{path}"), None, None)
    }

    fn api(
        &self,
        role: &str,
        path: &str,
        payload: Option<&Value>,
        deadline: Option<Instant>,
    ) -> Result<(u16, Value)> {
        let base = self.base.as_deref().context("missing listener")?;
        let token = self.creds[role]["token"]
            .as_str()
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
            .context("missing credential")?;
        let mut cmd = Command::new("curl");
        cmd.args([
            "-qSs",
            "--globoff",
            "--noproxy",
            "*",
            "-H",
            "@-",
            "-w",
            "\n%{http_code}",
        ]);
        if base.starts_with("https://") {
            cmd.args(["--cacert", &env::var("E7_CA")?]);
        }
        if let Some(payload) = payload {
            cmd.arg("--json").arg(payload.to_string());
        }
        let timeout = if let Some(deadline) = deadline {
            let ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis();
            // curl treats zero as no limit.
            ensure!(ms > 0, "CI form polling deadline expired");
            format!("{}.{:03}", ms / 1000, ms % 1000)
        } else {
            "30".to_owned()
        };
        let mut child = cmd
            .arg("--max-time")
            .arg(timeout)
            .arg(format!("{base}{path}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        writeln!(child.stdin.take().unwrap(), "PRIVATE-TOKEN: {token}")?;
        let output = child.wait_with_output()?;
        ensure!(output.status.success(), "curl failed");
        let s = String::from_utf8(output.stdout)?;
        let (body, status) = s.rsplit_once('\n').context("no status")?;
        Ok((status.parse()?, response_body(path, body)))
    }

    fn lookup(&self, role: &str, path: &str) -> Value {
        match self.request(role, path) {
            Ok((200, v)) => v,
            _ => Value::Null,
        }
    }

    fn check(
        &mut self,
        contract: &str,
        role: &str,
        path: &str,
        valid: impl FnOnce(&Value) -> bool,
    ) -> Value {
        let key = format!("GET {contract}");
        assert!(self.results.get(&key).is_none(), "duplicate route {key}");
        if self.base.is_none() {
            self.results[key] = json!(role);
            return Value::Null;
        }
        let (status, value) = self.request(role, path).unwrap_or_default();
        let (denied, _) = self.request("outsider", path).unwrap_or_default();
        let matched = status == 200 && valid(&value);
        self.results[key] =
            json!({"role":role,"status":status,"matched":matched,"outsider":denied});
        if matched { value } else { Value::Null }
    }

    fn collect(mut self) -> Value {
        access::run(&mut self);
        git::run(&mut self);
        ci::run(&mut self);
        review::run(&mut self);
        graphql::run(&mut self);
        self.results
    }
}

pub(super) fn catalog() -> Value {
    Probe {
        base: None,
        creds: Value::Null,
        state: Value::Null,
        results: json!({}),
    }
    .collect()
}

pub(super) fn verified(route: &str, result: &Value, role: &Value) -> bool {
    if let Some(operation) = route.strip_prefix("GraphQL ") {
        return graphql::verified(operation, result, role);
    }
    result["role"] == *role
        && result["status"] == 200
        && result["matched"] == true
        && result["outsider"] == 404
}

#[cfg(test)]
pub(super) fn fixture(route: &str, role: &Value) -> Value {
    if let Some(operation) = route.strip_prefix("GraphQL ") {
        return graphql::fixture(operation, role);
    }
    json!({"role":role,"status":200,"matched":true,"outsider":404})
}

pub(super) fn run(state: Value) -> Result<Value> {
    let base = env::var("E7_BASE")?;
    let port = base
        .strip_prefix("https://127.0.0.1:")
        .or_else(|| base.strip_prefix("http://127.0.0.1:"));
    ensure!(
        port.and_then(|s| s.parse::<u16>().ok())
            .is_some_and(|p| p != 0),
        "expected a loopback listener"
    );
    ensure!(super::manifest(&state), "invalid paired project manifest");
    let creds = serde_json::from_slice(&fs::read(env::var("E7_CREDS")?)?)?;
    let probe = Probe {
        base: Some(base),
        creds,
        state,
        results: json!({}),
    };
    let mut identities = std::collections::BTreeSet::new();
    for role in ["owner", "developer", "reporter", "outsider"] {
        let user = probe.lookup(role, "/user");
        let id = user["id"].as_u64().context("missing user ID")?;
        ensure!(
            id > 0
                && identities.insert(id)
                && user["username"].as_str().is_some_and(|s| !s.is_empty())
                && user["username"] == probe.creds[role]["username"]
                && user["id"] == probe.creds[role]["id"],
            "invalid or duplicate {role} identity"
        );
    }
    let marker = probe.lookup(
        "owner",
        &format!(
            "/projects/{}/issues/{}",
            probe.id("ui"),
            probe.state["marker"]["iid"]
        ),
    );
    ensure!(
        marker["title"] == probe.state["origin"] && marker["id"] == probe.state["marker"]["id"],
        "wrong project origin"
    );
    Ok(probe.collect())
}
