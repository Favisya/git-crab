use crate::{Api, GitAccount, Postgres, checked, serve};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn preserves_local_label_changes_and_retries_after_an_interrupted_import() {
    let temp = tempfile::Builder::new()
        .prefix("forge-label-export-")
        .tempdir()
        .unwrap();
    let root = temp.path();
    let postgres = Postgres::start(root);
    let (_app, base) = serve(postgres.forge(), root);
    let account = GitAccount::create(&postgres, root, &base, "alice");
    let api = Api::new(&base, &account);
    let project = api.post(
        "/api/v4/projects",
        json!({"name": "Labels", "initialize_with_readme": true}),
    );
    let scope = format!("/api/v4/projects/{}", project["id"].as_i64().unwrap());
    let labels = format!("{scope}/labels");
    let source = root.join("labels.ndjson");
    let row = |id: i64, title: &str, extra: &[(&str, Value)]| {
        let mut base = json!({"project_id": 8, "type": "ProjectLabel", "id": id,
                              "title": title, "color": "#246abc",
                              "description": "Imported from project", "priorities": []});
        for (key, value) in extra {
            base[key] = value.clone();
        }
        base
    };
    let write_rows = |rows: &[Value]| {
        fs::write(
            &source,
            rows.iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        )
        .unwrap();
    };
    let import = || {
        let mut command = postgres.forge();
        command.args([
            "import-labels",
            "--owner",
            "alice",
            "--name",
            "labels",
            "--source-project",
            "8",
            "--source",
        ]);
        command.arg(&source);
        command
    };
    let run = || String::from_utf8(checked(&mut import())).unwrap();
    let fails = |needle: &str| {
        let output = import().output().unwrap();
        assert!(
            !output.status.success(),
            "import unexpectedly succeeded: {needle}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(needle),
            "missing {needle:?} in stderr: {stderr}"
        );
    };
    // A pinned-CE-shaped export: one project label plus a group label the
    // importer must leave outside.
    write_rows(&[
        row(1, "test2", &[("color", json!("#428bca"))]),
        row(
            2,
            "group-label",
            &[
                ("project_id", json!(null)),
                ("type", json!("GroupLabel")),
                ("group_id", json!(15)),
            ],
        ),
    ]);
    assert!(run().contains("1 labels imported, 0 previously imported, 1 outside"));
    assert_eq!(
        api.get(&format!("{labels}/test2"))["color"],
        json!("#428bca")
    );
    write_rows(&[
        row(201, "archive", &[("archived", json!(true))]),
        row(
            203,
            "primary",
            &[(
                "priorities",
                json!([
                    {"project_id": 8, "priority": 2},
                    {"project_id": 88, "priority": 7},
                ]),
            )],
        ),
        row(204, "foreign", &[("project_id", json!(9))]),
        row(
            205,
            "group",
            &[
                ("project_id", json!(null)),
                ("type", json!("GroupLabel")),
                ("group_id", json!(15)),
            ],
        ),
    ]);
    let reports = thread::scope(|scope| {
        [scope.spawn(run), scope.spawn(run)].map(|handle| handle.join().unwrap())
    });
    assert!(
        reports
            .iter()
            .any(|reply| reply.contains("2 labels imported"))
    );
    assert!(
        reports
            .iter()
            .any(|reply| reply.contains("0 labels imported, 2 previously imported"))
    );
    let primary = api.get(&format!("{labels}/primary"));
    assert_eq!(primary["priority"], json!(2));
    assert_eq!(primary["description"], json!("Imported from project"));
    api.put(
        &format!("{labels}/primary"),
        json!({"new_name": "local-rename"}),
    );
    api.expect("DELETE", &format!("{labels}/archive"), None, 204);
    assert!(run().contains("0 labels imported"));
    let listed = api.get(&labels);
    let names: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|label| label["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"local-rename"));
    assert!(
        !names
            .iter()
            .any(|name| ["primary", "archive", "group", "foreign"].contains(name))
    );
    write_rows(&[
        row(200, "must-roll-back", &[]),
        row(203, "conflicting-new-name", &[]),
    ]);
    fails("changed since import");
    let listed = api.get(&labels);
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .all(|label| label["name"] != json!("must-roll-back"))
    );
    write_rows(&[row(3001, "collision", &[]), row(3002, "local-rename", &[])]);
    fails("already exists");
    let listed = api.get(&labels);
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .all(|label| label["name"] != json!("collision"))
    );
    write_rows(&[row(1, "duplicate", &[]), row(2, "duplicate", &[])]);
    fails("duplicate project label");
    // Kill the importer while its open transaction waits on an advisory lock,
    // so the partially applied batch must disappear atomically.
    let sql = "CREATE FUNCTION test_pause() RETURNS trigger LANGUAGE plpgsql AS $$\n\
BEGIN IF NEW.name='pause' THEN PERFORM pg_advisory_xact_lock(89702365); END IF; RETURN NEW; END; $$;\n\
CREATE TRIGGER pause_import AFTER INSERT ON project_labels FOR EACH ROW EXECUTE FUNCTION test_pause();";
    let mut psql = Command::new("psql");
    psql.args(["-XAt", "-d", postgres.dsn.as_str(), "-c", sql]);
    checked(&mut psql);
    let mut session = Command::new("psql")
        .args(["-XAtq", "-d", postgres.dsn.as_str()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lock_in = session.stdin.take().unwrap();
    lock_in
        .write_all(b"SELECT pg_advisory_lock(89702365);\n\\echo READY\n")
        .unwrap();
    lock_in.flush().unwrap();
    let mut lock_out = BufReader::new(session.stdout.take().unwrap());
    let mut ready = false;
    for _ in 0..150 {
        let mut line = String::new();
        if lock_out.read_line(&mut line).unwrap() == 0 {
            break;
        }
        if line.trim() == "READY" {
            ready = true;
            break;
        }
    }
    assert!(ready, "the lock session never reported READY");
    write_rows(&[row(2001, "before-pause", &[]), row(2002, "pause", &[])]);
    let mut child_command = import();
    child_command.stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = child_command.spawn().unwrap();
    let mut waiting = String::new();
    for _ in 0..150 {
        let mut query = Command::new("psql");
        query.args([
            "-XAt",
            "-d",
            postgres.dsn.as_str(),
            "-c",
            "SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND objid=89702365 AND NOT granted",
        ]);
        waiting = String::from_utf8(checked(&mut query))
            .unwrap()
            .trim()
            .to_owned();
        if waiting == "1" {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        waiting, "1",
        "the importer never waited on the advisory lock"
    );
    child.kill().unwrap();
    child.wait().unwrap();
    let listed = api.get(&labels);
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .all(|label| label["name"] != json!("before-pause"))
    );
    drop(lock_out);
    drop(lock_in);
    session.wait().unwrap();
    assert!(run().contains("2 labels imported"));
    let listed = api.get(&labels);
    let names: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|label| label["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"before-pause") && names.contains(&"pause"));
    api.get("/api/v4/projects/alice%2Flabels/labels?search=local-rename");
}
