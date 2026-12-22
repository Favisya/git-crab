use crate::{Api, GitAccount, Postgres, checked, serve};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const TIME: &str = "2020-01-02T03:04:05Z";

struct Lab {
    root: PathBuf,
    db: Postgres,
}

impl Lab {
    fn start(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            db: Postgres::start(root),
        }
    }

    fn rows(&self, name: &str, rows: &[Value]) -> PathBuf {
        let path = self.root.join(name);
        let lines: String = rows.iter().map(|row| format!("{row}\n")).collect();
        fs::write(&path, lines).unwrap();
        path
    }

    fn accounts(&self, rows: &[Value], existing: &str) -> Command {
        let source = self.rows("accounts.ndjson", rows);
        let mapping = self.root.join("existing.tsv");
        fs::write(&mapping, existing).unwrap();
        let mut command = self.db.forge();
        command
            .args(["import-accounts", "--source-instance", "ce-lab", "--source"])
            .arg(source)
            .arg("--existing")
            .arg(mapping);
        command
    }

    /// Import a relation of source project 8 into `owner/history`.
    fn relation(&self, command: &str, source: &Path) -> Command {
        let mut result = self.db.forge();
        result
            .args([command, "--owner", "owner", "--name", "history"])
            .args(["--source-project", "8", "--source"])
            .arg(source);
        result
    }

    /// Import a group tree without members for `owner`.
    fn group(&self, source: &Path, owner: &str) -> Command {
        let mut command = self.db.forge();
        command
            .args(["import-groups", "--owner", owner, "--source-root", "2"])
            .arg("--source")
            .arg(source);
        command
    }

    fn sql(&self, query: &str) -> String {
        let mut psql = Command::new("psql");
        psql.args([
            "-XAtq",
            "-v",
            "ON_ERROR_STOP=1",
            self.db.dsn.as_str(),
            "-c",
            query,
        ]);
        text(checked(&mut psql))
    }

    fn blocked(&self) -> String {
        self.sql("SELECT string_agg(username,',' ORDER BY username) FROM accounts WHERE blocked")
    }
}

fn text(output: Vec<u8>) -> String {
    String::from_utf8(output).unwrap().trim().to_owned()
}

fn account(id: i64, username: &str, state: &str, user_type: i64) -> Value {
    json!({
        "id": id, "username": username, "name": "Sam Doe", "state": state, "user_type": user_type,
        "external": false, "verified_primary_email": format!("user{id}@example.test"),
        "profile": {"bio": "Private note"},
    })
}

/// Run a command that must fail and return its message.
fn refused(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(!output.status.success());
    String::from_utf8(output.stderr).unwrap()
}

#[test]
#[ignore = "requires local PostgreSQL executables, Git, ssh-keygen and curl"]
fn restricted_authors_keep_their_history_without_access() {
    let temp = tempfile::Builder::new().prefix("gc-").tempdir().unwrap();
    let root = temp.path();
    let lab = Lab::start(root);
    let owner_token = text(checked(lab.db.forge().args(["create-user", "owner"])));
    let accounts = [
        account(7, "sam", "active", 0),
        account(8, "sam-old", "blocked", 0),
        account(9, "project_8_bot", "active", 6),
        account(10, "ghost", "active", 5),
        account(11, "GitLab-Security-Bot", "active", 8),
    ];
    let users = checked(&mut lab.accounts(&accounts, ""));
    assert_eq!(
        String::from_utf8_lossy(&users),
        "7\tsam\n8\tsam-old\n9\tproject_8_bot\n10\tghost\n"
    );
    assert_eq!(lab.blocked(), "ghost,project_8_bot,sam-old");
    let private = "SELECT string_agg(username,',') FROM accounts
                   WHERE primary_email IS NOT NULL OR profile_details IS NOT NULL";
    assert_eq!(lab.sql(private), "sam");
    let users_file = root.join("users.tsv");
    fs::write(&users_file, users).unwrap();

    let sam_token = text(checked(lab.db.forge().args(["rotate-token", "sam"])));
    let old_token = text(checked(lab.db.forge().args(["rotate-token", "sam-old"])));
    let (app, base) = serve(lab.db.forge(), root);
    let owner = GitAccount::with_token(root, &base, "owner", &owner_token);
    let sam = GitAccount::with_token(root, &base, "sam", &sam_token);
    let old = GitAccount::with_token(root, &base, "sam-old", &old_token);
    let owner = Api::new(&base, &owner);
    Api::new(&base, &old).expect("GET", "/api/v4/user", None, 403);
    let project = owner.post("/api/v4/projects", json!({"name": "history"}));
    let issues = format!("/api/v4/projects/{}/issues", project["id"]);

    // Every author is preserved, including two people with the same display name.
    let notes = [7, 9, 10].map(|author| {
        json!({
            "id": 100 + author, "project_id": 8, "noteable_type": "Issue", "noteable_id": 70,
            "note": format!("from {author}"), "system": false, "author_id": author,
            "created_at": TIME, "updated_at": TIME,
        })
    });
    let source = lab.rows(
        "issues.ndjson",
        &[json!({
            "id": 70, "iid": 18, "project_id": 8, "author_id": 8, "title": "Old report",
            "description": "text", "confidential": false, "state": "opened",
            "created_at": TIME, "updated_at": TIME,
            "notes": notes,
        })],
    );
    checked(
        lab.relation("import-issues", &source)
            .arg("--users")
            .arg(&users_file),
    );
    let issue = owner.get(&format!("{issues}/18"));
    assert_eq!(issue["author"]["username"], "sam-old");
    let notes = owner.get(&format!("{issues}/18/notes?sort=asc&order_by=created_at"));
    let mut authors: Vec<_> = notes
        .as_array()
        .unwrap()
        .iter()
        .map(|note| note["author"]["username"].as_str().unwrap())
        .collect();
    authors.sort_unstable();
    assert_eq!(authors, ["ghost", "project_8_bot", "sam"]);

    // The exported memberships do not mention that two of the users are restricted.
    let source = lab.rows(
        "members.ndjson",
        &[7, 8, 9].map(|user| {
            json!({"id": 400 + user, "source_type": "Project", "source_id": 8,
                   "user_id": user, "access_level": 40})
        }),
    );
    for _ in 0..2 {
        checked(
            lab.relation("import-project-members", &source)
                .arg("--users")
                .arg(&users_file),
        );
        let members = "SELECT string_agg(username,',') FROM members WHERE username<>'owner'";
        assert_eq!(lab.sql(members), "sam");
    }

    // Keys do not reach a restricted account.
    let key = root.join("key");
    checked(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"])
            .arg(&key),
    );
    let public = fs::read_to_string(key.with_extension("pub")).unwrap();
    let print = text(checked(Command::new("ssh-keygen").args(["-lf"]).arg(&key)));
    let fingerprint = print
        .split_whitespace()
        .nth(1)
        .unwrap()
        .trim_start_matches("SHA256:");
    let ssh = json!({
        "id": 1, "user_id": 8, "state": "active", "title": "Laptop", "key": public.trim(),
        "fingerprint_sha256": fingerprint, "usage_type": 1, "created_at": TIME,
        "expires_at": "2999-01-01T00:00:00Z", "isolated_organization": false,
    });
    let deploy = json!({
        "id": 2, "project_id": 8, "user_id": 8, "title": "Deploy", "key": public.trim(),
        "fingerprint_sha256": fingerprint, "created_at": TIME, "last_used_at": null,
        "expires_at": null, "can_push": true,
    });
    let mut command = lab.db.forge();
    command
        .args(["import-ssh-keys", "--source-instance", "ce-lab", "--source"])
        .arg(lab.rows("keys.ndjson", &[ssh]));
    let message = "source account 8 is restricted and cannot own credentials";
    assert!(refused(&mut command).contains(message));
    assert_eq!(lab.sql("SELECT count(*) FROM ssh_keys"), "0");

    // An account blocked before the cutover loses its access and does not get it back.
    let sam = Api::new(&base, &sam);
    sam.get("/api/v4/user");
    checked(&mut lab.accounts(&[account(7, "sam", "blocked", 0)], ""));
    sam.expect("GET", "/api/v4/user", None, 403);
    checked(&mut lab.accounts(&accounts, ""));
    sam.expect("GET", "/api/v4/user", None, 403);
    assert_eq!(lab.blocked(), "ghost,project_8_bot,sam,sam-old");

    // Deploy keys are imported while the server is stopped.
    drop(app);
    let source = lab.rows("deploy.ndjson", &[deploy]);
    let mut command = lab.relation("import-deploy-keys", &source);
    let refusal = refused(command.args(["--source-instance", "ce-lab"]));
    assert!(refusal.contains(message), "{refusal}");
    assert_eq!(lab.sql("SELECT count(*) FROM ssh_keys"), "0");
}

#[test]
#[ignore = "requires local PostgreSQL executables"]
fn account_replays_respect_local_decisions() {
    let temp = tempfile::Builder::new().prefix("gc-").tempdir().unwrap();
    let lab = Lab::start(temp.path());
    checked(lab.db.forge().args(["create-user", "local"]));
    let active = account(7, "sam", "active", 0);
    let bot = account(11, "GitLab-Security-Bot", "active", 8);

    // A restricted author never takes over an active local account, by name or by mapping.
    let taken = account(8, "local", "blocked", 0);
    let message = refused(&mut lab.accounts(&[active.clone(), taken], ""));
    assert!(message.contains("source account 8"), "{message}");
    let message = refused(&mut lab.accounts(&[active.clone(), bot.clone()], "11\tlocal\n"));
    assert!(
        message.contains("mapped to an active local user"),
        "{message}"
    );
    assert_eq!(lab.sql("SELECT count(*) FROM gitlab_account_imports"), "0");

    // The operator can choose a new name for an author, or reuse a blocked account.
    checked(&mut lab.accounts(&[active.clone(), bot.clone()], "11\tsecurity-bot\n"));
    assert_eq!(lab.blocked(), "security-bot");
    lab.sql("UPDATE accounts SET blocked=true WHERE username='local'");
    checked(&mut lab.accounts(&[account(8, "gone", "deactivated", 0)], "8\tlocal\n"));
    assert_eq!(lab.blocked(), "local,security-bot");

    // A local block and a rename on the source do not change the identity.
    lab.sql("UPDATE accounts SET blocked=true WHERE username='sam'");
    let renamed = account(7, "samuel", "active", 0);
    let output = checked(&mut lab.accounts(&[renamed], ""));
    assert_eq!(output, b"7\tsam\n");
    assert_eq!(lab.blocked(), "local,sam,security-bot");

    // An import does not lock out an administrator.
    lab.sql("UPDATE accounts SET blocked=false,instance_admin=true WHERE username='sam'");
    let message = refused(&mut lab.accounts(&[account(7, "sam", "blocked", 0)], ""));
    assert!(message.contains("is an administrator"), "{message}");
    assert_eq!(lab.blocked(), "local,security-bot");
}

#[test]
#[ignore = "requires local PostgreSQL executables"]
fn an_attribution_only_account_cannot_own_a_group() {
    let temp = tempfile::Builder::new().prefix("gc-").tempdir().unwrap();
    let lab = Lab::start(temp.path());
    let accounts = [
        account(7, "sam", "active", 0),
        account(8, "sam-old", "blocked", 0),
    ];
    let users = temp.path().join("users.tsv");
    fs::write(&users, checked(&mut lab.accounts(&accounts, ""))).unwrap();
    let source = temp.path().join("groups");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("_all.ndjson"), "2\n").unwrap();
    let group = json!({"id": 2, "name": "Team", "path": "team", "parent_id": null});
    fs::write(source.join("2.json"), group.to_string()).unwrap();

    let traces = "SELECT (SELECT count(*) FROM namespaces WHERE kind='group'),
                         (SELECT count(*) FROM gitlab_group_imports),
                         (SELECT count(*) FROM group_members)";
    let message = "account sam-old exists only as the author of imported records";
    let refusal = refused(&mut lab.group(&source, "sam-old"));
    assert!(refusal.contains(message), "{refusal}");
    let refusal = refused(lab.group(&source, "sam-old").arg("--users").arg(&users));
    assert!(refusal.contains(message), "{refusal}");
    assert_eq!(lab.sql(traces), "0|0|0");

    // An active owner succeeds, also when the import is repeated with the memberships.
    checked(&mut lab.group(&source, "sam"));
    checked(lab.group(&source, "sam").arg("--users").arg(&users));
    assert_eq!(lab.sql(traces), "1|1|1");
}
