use crate::{Api, GitAccount, Postgres, checked, serve};
use serde_json::{Value, json};
use std::{fs, thread};

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn preserves_ce_milestone_iids_dates_and_local_changes() {
    let temp = tempfile::Builder::new()
        .prefix("forge-milestone-import-")
        .tempdir()
        .unwrap();
    let root = temp.path();
    let postgres = Postgres::start(root);
    let (_app, base) = serve(postgres.forge(), root);
    let owner_account = GitAccount::create(&postgres, root, &base, "alice");
    let owner = Api::new(&base, &owner_account);
    let project = owner.post(
        "/api/v4/projects",
        json!({"name": "milestones", "initialize_with_readme": true}),
    );
    let milestones = format!(
        "/api/v4/projects/{}/milestones",
        project["id"].as_i64().unwrap()
    );
    let file = root.join("milestones.ndjson");
    let import = || {
        let mut command = postgres.forge();
        command.args([
            "import-milestones",
            "--owner",
            "alice",
            "--name",
            "milestones",
            "--source-project",
            "5",
            "--source",
        ]);
        command.arg(&file);
        command
    };
    let run = || String::from_utf8(checked(&mut import())).unwrap();
    let write = |rows: &[Value]| {
        fs::write(
            &file,
            rows.iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        )
        .unwrap();
    };
    let listed = |owner: Api<'_>| owner.get(&milestones).as_array().unwrap().clone();
    // A prepared export file imports the same way as generated rows.
    let fixture = |iid: i64, title: &str| {
        json!({
            "id": 700 + iid, "iid": iid, "project_id": 5, "title": title,
            "description": "prepared export", "due_date": "2021-01-05",
            "start_date": "2021-01-01", "state": "active",
            "created_at": "2020-01-01T00:00:00Z", "updated_at": "2020-01-02T00:00:00Z",
        })
    };
    write(&[
        fixture(20, "fixture one"),
        fixture(21, "fixture two"),
        json!({"id": 702, "iid": 22, "project_id": 99, "title": "outside"}),
    ]);
    assert!(run().contains("2 milestones imported, 0 previously imported, 1 outside"));
    let actual = listed(owner);
    for line in fs::read_to_string(&file).unwrap().lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        if row["project_id"] != json!(5) {
            continue;
        }
        let imported = actual
            .iter()
            .find(|milestone| milestone["iid"] == row["iid"])
            .unwrap();
        assert_eq!(imported["title"], row["title"]);
        assert_eq!(imported["due_date"], row["due_date"]);
    }
    let row = json!({
        "id": 810, "iid": 30, "project_id": 5, "title": "release",
        "description": "archived milestone", "due_date": "2020-04-19",
        "start_date": "2020-02-01", "state": "closed",
        "created_at": "2019-01-01T01:02:03Z", "updated_at": "2020-02-29T10:00:12Z",
    });
    let mut remove = row.clone();
    remove["id"] = json!(811);
    remove["iid"] = json!(31);
    remove["title"] = json!("remove");
    write(&[
        row.clone(),
        remove,
        json!({"project_id": 99, "title": null}),
        json!({"group_id": 5, "title": null}),
    ]);
    let replies: Vec<String> = thread::scope(|scope| {
        let handles: Vec<_> = (0..2).map(|_| scope.spawn(run)).collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect()
    });
    assert!(
        replies
            .iter()
            .any(|reply| reply.contains("2 milestones imported"))
    );
    assert!(
        replies
            .iter()
            .any(|reply| reply.contains("0 milestones imported, 2 previously imported"))
    );
    let imported = listed(owner);
    let by_iid = |iid: i64| {
        imported
            .iter()
            .find(|milestone| milestone["iid"] == json!(iid))
            .unwrap()
    };
    let old = by_iid(30);
    assert_eq!(old["title"], json!("release"));
    assert_eq!(old["start_date"], json!("2020-02-01"));
    assert_eq!(old["due_date"], json!("2020-04-19"));
    assert_eq!(old["state"], json!("closed"));
    assert!(
        old["created_at"]
            .as_str()
            .unwrap()
            .starts_with("2019-01-01T01:02:03")
    );
    owner.expect(
        "PUT",
        &format!("{milestones}/{}", old["id"]),
        Some(json!({"title": "edited"})),
        200,
    );
    owner.expect(
        "DELETE",
        &format!("{milestones}/{}", by_iid(31)["id"]),
        None,
        204,
    );
    assert!(run().contains("0 milestones imported"));
    let after_edit = listed(owner);
    let titles: Vec<&str> = after_edit
        .iter()
        .filter(|milestone| milestone["iid"].as_i64().unwrap() >= 30)
        .map(|milestone| milestone["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["edited"]);
    let mut rollback = row.clone();
    rollback["id"] = json!(809);
    rollback["iid"] = json!(32);
    rollback["title"] = json!("rollback");
    let mut changed = row.clone();
    changed["title"] = json!("changed upstream");
    write(&[rollback, changed]);
    let failed = import().output().unwrap();
    assert!(String::from_utf8_lossy(&failed.stderr).contains("changed since import"));
    assert!(
        !listed(owner)
            .iter()
            .any(|milestone| milestone["title"] == json!("rollback"))
    );
    let mut collision = row.clone();
    collision["id"] = json!(900);
    collision["iid"] = json!(30);
    collision["title"] = json!("collision");
    write(&[collision]);
    let failed = import().output().unwrap();
    assert!(String::from_utf8_lossy(&failed.stderr).contains("already exists"));
    let next = owner.post(&milestones, json!({"title": "next"}));
    assert_eq!(next["iid"], json!(32));
    let clone = root.join("clone");
    checked(
        owner_account
            .git(root)
            .args(["clone", &format!("{base}/alice/milestones.git")])
            .arg(&clone),
    );
    checked(owner_account.git(&clone).args(["fsck", "--full"]));
}
