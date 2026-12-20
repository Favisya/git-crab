//! Exercise the private projects through the client listener. The two requests
//! use different principals but the very same URL, including any query string.
mod access;
mod ci;
mod git;
mod graphql;
mod nuget;
mod public;
mod review;

pub(super) use graphql::contract as graphql_contract;

pub(super) const PROJECT_QUERY: &str = "getPermissions";

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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
fn response_body(path: &str, body: &[u8]) -> Value {
    let path = path.split('?').next().unwrap();
    if path.ends_with("/repository/archive") {
        return git::archived_config(body).unwrap_or_default();
    }
    let binary =
        |bytes: &[u8]| json!({"size":bytes.len(),"sha256":format!("{:x}", Sha256::digest(bytes))});
    if path.ends_with("/jobs/artifacts/main/download") {
        return ci::archived_artifact(body)
            .as_deref()
            .map_or(Value::Null, binary);
    }
    if path.ends_with("/artifacts/assembled.bin")
        || path.ends_with("/jobs/artifacts/main/raw/assembled.bin")
        || path.ends_with("/download")
    {
        return binary(body);
    }
    if path.ends_with("/raw")
        || path.ends_with("/raw_diffs")
        || path.ends_with("/packages/pypi/simple")
        || path.ends_with("/packages/nuget/v2")
        || path.contains("/packages/nuget/v2/")
        || path.contains("/uploads/")
    {
        return std::str::from_utf8(body).map_or(Value::Null, |v| Value::String(v.to_owned()));
    }
    serde_json::from_slice(body).unwrap_or_default()
}

#[test]
fn raw_responses_preserve_quotes_and_line_endings() {
    let path = "/projects/1/snippets/2/files/main/demo.txt/raw?ref=main";
    assert_eq!(response_body(path, b"example"), "example");
    assert_ne!(response_body(path, br#""example""#), "example");
    assert_ne!(response_body(path, b"example\n"), "example");
    assert!(response_body("/projects/1/users", b"invalid").is_null());
    let path = "/projects/1/jobs/2/artifacts/assembled.bin";
    assert_eq!(response_body(path, b"\xff\n")["size"], 2);
    assert_ne!(
        response_body(path, b"\xff\n")["sha256"],
        response_body(path, b"\xff")["sha256"]
    );
}

fn empty(v: &Value) -> bool {
    v.as_array().is_some_and(Vec::is_empty)
}

fn issue_counts(v: &Value, opened: usize) -> bool {
    let counts = &v["statistics"]["counts"];
    counts["all"] == opened && counts["opened"] == opened && counts["closed"] == 0
}

fn project_label(state: &Value) -> &str {
    state["ui"]["title"]
        .as_str()
        .and_then(|s| s.strip_prefix("E7 work item "))
        .filter(|s| s.len() == 10 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or("invalid")
}

// Some endpoints filter the same request for the outsider instead of denying
// the entire route. Check the absence of the member's private data.
fn filtered(route: &str) -> bool {
    matches!(
        route,
        "GET /projects"
            | "GET /groups"
            | "GET /namespaces"
            | "GET /issues"
            | "GET /issues_statistics"
            | "GET /snippets"
            | "GET /snippets/all"
            | "GET /user/emails"
            | "GET /notification_settings"
    )
}

fn shared(route: &str) -> bool {
    nuget::contract(route).is_some()
        || route.starts_with("GET /templates/")
        || matches!(
            route,
            "GET /metadata"
                | "GET /version"
                | "GET /snippets/public"
                | "GET /todos"
                | "GET /user_counts"
                | "GET /user/status"
                | "GET /users"
                | "GET /users/:id"
                | "GET /users/:user_id/status"
        )
}

fn member_status(route: &str) -> u16 {
    if route == "GET /groups/:id/integrations" {
        403
    } else {
        200
    }
}

pub(super) fn rest_contract(route: &str) -> &'static str {
    if route.starts_with("GET /projects/:id/jobs/artifacts/:ref_name/") {
        "Owner reads the last successful main producer's assembled.bin with the manifest size and SHA-256, outsider HTTP 404"
    } else if route == "GET /user/emails" {
        "Reporter and outsider each see only their own confirmed primary address with distinct IDs"
    } else if route == "GET /user/emails/:email_id" {
        "Reporter sees the listed primary address by ID, outsider HTTP 404 for that ID"
    } else if route == "GET /notification_settings" {
        "Reporter and outsider each see participating notifications at their own primary address"
    } else if route.ends_with("/:id/notification_settings") {
        "member inherits global notifications without disclosing an email, outsider HTTP 404"
    } else if member_status(route) == 403 {
        "pending group deletion denies the owner HTTP 403 and hides the group from the outsider HTTP 404"
    } else if filtered(route) {
        "verified member response and outsider HTTP 200 without private results"
    } else if let Some(expected) = nuget::contract(route) {
        expected
    } else if shared(route) {
        "identical verified HTTP 200 responses for member and outsider"
    } else {
        "verified HTTP 200 response and outsider HTTP 404"
    }
}

impl Probe {
    fn id(&self, name: &str) -> u64 {
        self.state["projects"][name].as_u64().unwrap_or_default()
    }

    fn request(&self, role: &str, path: &str) -> Result<(u16, Value)> {
        let route = format!("GET {}", path.split('?').next().unwrap());
        ensure!(
            (path == "/user"
                || [
                    "/projects/",
                    "/groups/",
                    "/namespaces/",
                    "/snippets/",
                    "/user/emails/",
                    "/users/"
                ]
                .iter()
                .any(|prefix| path.starts_with(prefix))
                || filtered(&route)
                || shared(&route))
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
        let split = output
            .stdout
            .iter()
            .rposition(|b| *b == b'\n')
            .context("no status")?;
        let body = &output.stdout[..split];
        let status = std::str::from_utf8(&output.stdout[split + 1..])?;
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
        let (outsider, other) = self.request("outsider", path).unwrap_or_default();
        let matched = status == member_status(&key) && valid(&value);
        self.results[&key] =
            json!({"role":role,"status":status,"matched":matched,"outsider":outsider});
        if filtered(&key) {
            self.results[key]["isolated"] = json!(match contract {
                "/issues_statistics" => issue_counts(&other, 0),
                "/user/emails" | "/notification_settings" => {
                    public::own_settings(contract, &self.creds["outsider"]["username"], &other)
                        && (contract != "/user/emails" || other[0]["id"] != value[0]["id"])
                }
                _ => empty(&other),
            });
        } else if shared(&key) {
            self.results[key]["identical"] = json!(value == other);
        }
        if matched { value } else { Value::Null }
    }

    fn check_empty_lists(&mut self, role: &str, template: &str, path: &str, suffixes: &[&str]) {
        for suffix in suffixes {
            self.check(
                &format!("{template}/{suffix}"),
                role,
                &format!("{path}/{suffix}"),
                empty,
            );
        }
    }

    fn collect(mut self) -> Value {
        public::run(&mut self);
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
        && result["status"] == member_status(route)
        && result["matched"] == true
        && if filtered(route) {
            result["outsider"] == 200 && result["isolated"] == true
        } else if shared(route) {
            result["outsider"] == 200 && result["identical"] == true
        } else {
            result["outsider"] == 404
        }
}

#[cfg(test)]
pub(super) fn fixture(route: &str, role: &Value) -> Value {
    if let Some(operation) = route.strip_prefix("GraphQL ") {
        return graphql::fixture(operation, role);
    }
    if filtered(route) {
        json!({"role":role,"status":200,"matched":true,"outsider":200,"isolated":true})
    } else if shared(route) {
        json!({"role":role,"status":200,"matched":true,"outsider":200,"identical":true})
    } else {
        json!({"role":role,"status":member_status(route),"matched":true,"outsider":404})
    }
}

#[test]
fn private_search_results_must_be_hidden() {
    let role = json!("owner");
    let mut result = fixture("GET /projects", &role);
    assert!(verified("GET /projects", &result, &role));
    result["isolated"] = json!(false);
    assert!(!verified("GET /projects", &result, &role));
    assert!(!issue_counts(
        &json!({"statistics":{"counts":{"all":1,"opened":0,"closed":1}}}),
        0
    ));
    assert!(!empty(&Value::Null));
    let mut same = fixture("GET /users/:id", &role);
    assert!(verified("GET /users/:id", &same, &role));
    assert!(!verified("GET /projects", &same, &role));
    same["identical"] = json!(false);
    assert!(!verified("GET /users/:id", &same, &role));
    let restricted = "GET /groups/:id/integrations";
    let mut pending = fixture(restricted, &role);
    assert!(verified(restricted, &pending, &role));
    pending["status"] = json!(200);
    assert!(!verified(restricted, &pending, &role));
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
