// Run only on an isolated synthetic instance. The owner pushes a commit,
// enables a project runner and sends a push event to the local recorder.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::Write,
    net::TcpStream,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn checked(c: &mut Command, input: &[u8]) -> Vec<u8> {
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    // Registration and HTTP errors may include credentials.
    assert!(
        out.status.success(),
        "{:?} failed with {}",
        c.get_program(),
        out.status
    );
    out.stdout
}

fn parsed(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_else(|| panic!("missing {k}"))
}

fn local(origin: &str) -> &str {
    assert!(
        origin
            .strip_prefix("http://127.0.0.1:")
            .unwrap()
            .parse::<u16>()
            .is_ok()
    );
    origin
}

fn request(
    origin: &str,
    container: Option<&str>,
    method: &str,
    path: &str,
    headers: &str,
    data: Option<&[u8]>,
    status: u16,
) -> Vec<u8> {
    let mut command = if let Some(name) = container {
        let mut c = Command::new("docker");
        c.args(["exec", "-i", name, "curl"]);
        c
    } else {
        Command::new("curl")
    };
    // Keep headers off argv, including when targeting the CE registry over docker exec.
    let mut config = String::new();
    for header in headers.lines() {
        assert!(!header.contains(['"', '\\', '\r']));
        config.push_str(&format!("header = \"{header}\"\n"));
    }
    if let Some(bytes) = data {
        let body = std::str::from_utf8(bytes).unwrap();
        config.push_str(&format!(
            "data-binary = {}\n",
            serde_json::to_string(body).unwrap()
        ));
    }
    let raw = checked(
        command.args([
            "-q",
            "--noproxy",
            "*",
            "-sS",
            "--max-time",
            "40",
            "-K",
            "-",
            "-X",
            method,
            "-w",
            if status == 202 {
                "%header{location}%{http_code}"
            } else {
                "%{http_code}"
            },
            &format!("{origin}{path}"),
        ]),
        config.as_bytes(),
    );
    let (body, code) = raw.split_at(raw.len() - 3);
    assert_eq!(
        std::str::from_utf8(code).unwrap(),
        status.to_string(),
        "{method} {}",
        path.split('?').next().unwrap()
    );
    body.to_vec()
}

fn wait(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for server");
        thread::sleep(Duration::from_millis(500));
    }
}

fn push(
    work: &Path,
    base: &str,
    project: &str,
    auth: &str,
    main: &str,
    tag: &str,
) -> (String, Vec<u8>) {
    let repo = work.join("clone");
    let git = |args: &[&str]| {
        let mut c = Command::new("git");
        c.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env("GIT_CONFIG_VALUE_0", auth)
            .current_dir(if repo.exists() { repo.as_path() } else { work });
        checked(c.args(args), b"")
    };
    git(&[
        "clone",
        "-b",
        "main",
        &format!("{base}/{project}.git"),
        "clone",
    ]);
    assert_eq!(git(&["rev-parse", "HEAD"]), format!("{main}\n").as_bytes());
    assert_eq!(git(&["ls-files"]), b"README.md\n");
    let readme = fs::read(repo.join("README.md")).unwrap();
    assert_eq!(readme, b"# Interface parity\n");
    let pipeline = format!(
        r#"offline:
  tags: [{tag}]
  script:
    - test "$(git rev-parse HEAD)" = "$CI_COMMIT_SHA"
    - cp README.md proof.txt
    - sha256sum proof.txt
  artifacts:
    paths: [proof.txt]
"#
    );
    fs::write(repo.join(".gitlab-ci.yml"), pipeline).unwrap();
    git(&["add", ".gitlab-ci.yml"]);
    git(&[
        "-c",
        "user.name=E8 Offline",
        "-c",
        "user.email=eoffline@example.invalid",
        "commit",
        "-m",
        "Offline checkout",
    ]);
    let sha = String::from_utf8(git(&["rev-parse", "HEAD"]))
        .unwrap()
        .trim()
        .to_owned();
    git(&["push", "origin", &format!("HEAD:refs/heads/{tag}")]);
    (sha, readme)
}

fn runner(dir: &Path, url: &str, name: &str, token: &str) {
    for args in [
        vec![
            "register",
            "--non-interactive",
            "--executor",
            "shell",
            "--name",
            name,
        ],
        vec![
            "run-single",
            "-r",
            name,
            "--max-builds",
            "1",
            "--wait-timeout",
            "40",
        ],
    ] {
        let mut cmd = Command::new("timeout");
        cmd.env_clear()
            .env("PATH", env::var("PATH").unwrap())
            .env("HOME", dir)
            .current_dir(dir)
            .env("CI_SERVER_URL", url)
            .env("CONFIG_FILE", dir.join("config.toml"))
            .env("RUNNER_BUILDS_DIR", dir.join("builds"))
            .env("RUNNER_CACHE_DIR", dir.join("cache"))
            .arg("120")
            .arg(env::var("GITLAB_RUNNER").unwrap());
        if args[0] == "register" {
            cmd.env("CI_SERVER_TOKEN", token);
        }
        checked(cmd.args(args), b"");
    }
}

#[test]
#[ignore = "uses an isolated CE owner or its migrated Forge account and an official shell runner"]
fn standalone() {
    let file = env::var("CUTOVER_FIXTURE").unwrap();
    let cfg = parsed(&fs::read(&file).unwrap());
    let base = local(field(&cfg, "base"));
    let owner = field(&cfg, "username");
    assert_eq!(owner, "eoffline");
    let project = "eoffline/interface-parity";
    let token = field(&cfg, "token");
    assert!(!token.contains(['\n', '\r']));
    let header = format!("PRIVATE-TOKEN: {token}");
    let reference = match env::var("CUTOVER_SIDE").unwrap().as_str() {
        "ce" => true,
        "forge" => false,
        _ => panic!("set CUTOVER_SIDE to ce or forge"),
    };
    assert_eq!(cfg["ce_container"].is_string(), reference);
    let source = &cfg["source"];
    assert_eq!(source.is_object(), !reference);
    let disconnected = || {
        if !reference {
            let ce = local(field(&cfg, "stopped_ce"));
            assert_ne!(base, ce);
            assert!(
                TcpStream::connect(ce.strip_prefix("http://").unwrap())
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused),
                "CE is reachable"
            );
            assert_eq!(
                checked(
                    Command::new("docker").args([
                        "inspect",
                        "--format",
                        "{{.State.Running}}",
                        field(&cfg, "stopped_container")
                    ]),
                    b""
                ),
                b"false\n"
            );
        }
    };
    disconnected();
    let root = tempfile::tempdir().unwrap();
    let work = root.path();
    let path = format!("/projects/{}", cfg["project"].as_u64().unwrap());
    let api = |method: &str, endpoint: &str, data: Option<Value>, status: u16| {
        let payload = data.map(|v| serde_json::to_vec(&v).unwrap());
        let reply = request(
            base,
            None,
            method,
            &format!("/api/v4{endpoint}"),
            &format!("{header}\nContent-Type: application/json"),
            payload.as_deref(),
            status,
        );
        if reply.is_empty() {
            Value::Null
        } else {
            parsed(&reply)
        }
    };
    let get = |url: &str| api("GET", &format!("{path}{url}"), None, 200);
    let meta = get("");
    assert_eq!(meta["path_with_namespace"], project);
    assert_eq!(meta["visibility"], "private");
    assert_eq!(meta["namespace"]["kind"], "user");
    let user = api("GET", "/user", None, 200);
    assert_eq!(user["username"], owner);
    assert_eq!(meta["namespace"]["path"], owner);
    request(base, None, "GET", &format!("/api/v4{path}"), "", None, 404);
    assert_eq!(
        get("/repository/branches/main")["commit"]["id"],
        cfg["main"]
    );
    let read = |suffix: &str| {
        request(
            base,
            None,
            "GET",
            &format!("/api/v4{path}{suffix}"),
            &header,
            None,
            200,
        )
    };
    let auth = format!(
        "Authorization: Basic {}",
        STANDARD.encode(format!("{owner}:{token}"))
    );
    assert_eq!(meta["permissions"]["project_access"]["access_level"], 50);
    assert_eq!(get("/repository/branches/main")["protected"], true);
    let check_import = || {
        if reference {
            return;
        }
        assert_eq!(source["project"], meta["id"]);
        assert_eq!(source["main"], cfg["main"]);
        let branch = field(source, "branch");
        assert!(
            branch.starts_with("offline-")
                && branch
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        );
        let job = source["job"].as_u64().unwrap();
        let pipeline = source["pipeline"].as_u64().unwrap();
        assert_eq!(
            get(&format!("/repository/branches/{branch}"))["commit"]["id"],
            source["push"]
        );
        let run = get(&format!("/pipelines/{pipeline}"));
        assert_eq!(run["sha"], source["push"]);
        assert_eq!(run["status"], "success");
        assert_eq!(get(&format!("/jobs/{job}"))["pipeline"]["id"], pipeline);
        assert_eq!(
            digest(&read(&format!("/jobs/{job}/artifacts"))),
            source["archive"]
        );
        assert_eq!(
            digest(&read(&format!("/jobs/{job}/trace"))),
            source["trace"]
        );
        let proof = read(&format!("/packages/generic/{branch}/1.0.0/proof.txt"));
        assert_eq!(digest(&proof), source["proof"]);
        assert_eq!(
            oci(&cfg, &auth, project, branch, &proof, false),
            source["manifest"]
        );
    };
    // Read the original bytes before any write, including the browser edit.
    check_import();
    let browser = parsed(&checked(
        Command::new("node").args(["tests/visual/ce_assets.cjs", &file]),
        b"",
    ));
    assert_eq!(browser["origins"], json!([base]));

    let tag = format!("offline-{}", uuid::Uuid::new_v4().simple());
    let hook = api(
        "POST",
        &format!("{path}/hooks"),
        Some(json!({"url":format!("{}/{}",local(field(&cfg,"sink")),tag),"push_events":true})),
        201,
    );
    let hook_path = format!("/hooks/{}", hook["id"]);
    let (sha, readme) = push(work, base, project, &auth, field(&cfg, "main"), &tag);
    assert_eq!(
        get(&format!("/repository/branches/{tag}"))["commit"]["id"],
        sha
    );
    let events_path = format!("{hook_path}/events");
    wait(|| !get(&events_path).as_array().unwrap().is_empty());
    let events = get(&events_path);
    assert_eq!(events.as_array().unwrap().len(), 1);
    assert_eq!(events[0]["request_data"]["after"], sha);
    assert_eq!(events[0]["response_status"], "200");
    api("DELETE", &format!("{path}{hook_path}"), None, 204);
    let registered = api(
        "POST",
        "/user/runners",
        Some(
            json!({"runner_type":"project_type","project_id":meta["id"],"tag_list":[tag],"run_untagged":false}),
        ),
        201,
    );
    let pipelines = format!("/pipelines?ref={tag}");
    wait(|| !get(&pipelines).as_array().unwrap().is_empty());
    let created = get(&pipelines);
    assert_eq!(created.as_array().unwrap().len(), 1);
    let pipeline = &created[0];
    assert_eq!(pipeline["sha"], sha);
    assert_eq!(pipeline["source"], "push");
    runner(work, base, &tag, field(&registered, "token"));
    api(
        "DELETE",
        &format!("/runners/{}", registered["id"]),
        None,
        204,
    );
    let url = format!("/pipelines/{}", pipeline["id"]);
    wait(|| {
        let state = get(&url);
        assert_ne!(state["status"], "failed");
        state["status"] == "success"
    });
    let jobs = get(&format!("{url}/jobs"));
    assert_eq!(jobs.as_array().unwrap().len(), 1);
    let job = &jobs[0];
    assert_eq!(job["status"], "success");
    assert_eq!(job["commit"]["id"], sha);
    let proof = read(&format!("/jobs/{}/artifacts/proof.txt", job["id"]));
    assert_eq!(proof, readme);
    let trace = read(&format!("/jobs/{}/trace", job["id"]));
    assert!(String::from_utf8_lossy(&trace).contains(&digest(&readme)[7..]));
    let package = format!("/packages/generic/{tag}/1.0.0/proof.txt");
    request(
        base,
        None,
        "PUT",
        &format!("/api/v4{path}{package}"),
        &format!("{header}\nContent-Type: application/octet-stream"),
        Some(&proof),
        201,
    );
    assert_eq!(read(&package), proof);
    let manifest = oci(&cfg, &auth, project, &tag, &proof, true);
    let archive = read(&format!("/jobs/{}/artifacts", job["id"]));
    check_import();
    disconnected();
    let report = json!({
        "side": if reference {"ce"} else {"forge"},
        "project":meta["id"], "owner":owner, "main":cfg["main"],
        "branch":tag, "push":sha, "pipeline":pipeline["id"], "job":job["id"],
        "archive":digest(&archive),"trace":digest(&trace),"webhook_status":200,
        "manifest":manifest,"proof":digest(&proof),"browser":browser
    });
    println!("{report}");
}

fn oci(cfg: &Value, auth: &str, project: &str, tag: &str, proof: &[u8], publish: bool) -> String {
    let name = format!("{project}/proof");
    let url = local(field(cfg, "registry"));
    let token = parsed(&request(
        local(field(cfg, "base")),
        None,
        "GET",
        &format!("/jwt/auth?service=container_registry&scope=repository:{name}:pull,push"),
        auth,
        None,
        200,
    ));
    let jwt = format!("Authorization: Bearer {}", field(&token, "token"));
    let container = cfg["ce_container"].as_str();
    let prefix = format!("/v2/{name}");
    let call = |method: &str, suffix: &str, header: &str, body: Option<&[u8]>, code: u16| {
        request(
            url,
            container,
            method,
            &format!("{prefix}/{suffix}"),
            &format!("{jwt}\n{header}"),
            body,
            code,
        )
    };
    let config =
        br#"{"architecture":"amd64","os":"linux","rootfs":{"type":"layers","diff_ids":[]}}"#;
    let manifest_type = "application/vnd.oci.image.manifest.v1+json";
    let desc =
        |ty: &str, bytes: &[u8]| json!({"mediaType":ty,"digest":digest(bytes),"size":bytes.len()});
    let manifest = serde_json::to_vec(&json!({
        "schemaVersion":2,"mediaType":manifest_type,
        "config":desc("application/vnd.oci.image.config.v1+json",config),
        "layers":[desc("text/plain",proof)]
    }))
    .unwrap();
    for bytes in [config.as_slice(), proof] {
        let sha = digest(bytes);
        if publish {
            let start = call("POST", "blobs/uploads/", "", Some(b""), 202);
            let location = std::str::from_utf8(&start).unwrap();
            let relative = location
                .strip_prefix(url)
                .unwrap_or(location)
                .strip_prefix(&format!("{prefix}/"))
                .unwrap();
            assert!(relative.starts_with("blobs/uploads/") && relative.contains('?'));

            call(
                "PUT",
                &format!("{relative}&digest={sha}"),
                "Content-Type: application/octet-stream",
                Some(bytes),
                201,
            );
        }
        assert_eq!(call("GET", &format!("blobs/{sha}"), "", None, 200), bytes);
    }
    if publish {
        call(
            "PUT",
            &format!("manifests/{tag}"),
            &format!("Content-Type: {manifest_type}"),
            Some(&manifest),
            201,
        );
    }
    request(
        url,
        container,
        "GET",
        &format!("{prefix}/manifests/{tag}"),
        "",
        None,
        401,
    );
    for ident in [tag, &digest(&manifest)] {
        assert_eq!(
            call(
                "GET",
                &format!("manifests/{ident}"),
                &format!("Accept: {manifest_type}"),
                None,
                200
            ),
            manifest
        );
    }
    digest(&manifest)
}
