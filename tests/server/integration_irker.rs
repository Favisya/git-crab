use super::{
    Postgres,
    deploy_keys::{api, auth_for},
    serve, wait_for,
};
use serde_json::{Value, json};
use std::{io::Read, net::TcpListener, time::Duration};

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn irker_uses_only_the_approved_tcp_listener_and_sends_one_json_line_per_message() {
    let root = tempfile::tempdir().unwrap();
    let db = Postgres::start(root.path());
    let owner = auth_for(&db, "irc-owner");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let mut command = db.forge();
    command.env("FORGE_IRKER_SERVERS", address.to_string());
    let (_app, base) = serve(command, root.path());
    let project = api(
        &base,
        "/api/v4/projects",
        &owner,
        "POST",
        Some(json!({"name":"irker-test","initialize_with_readme":true})),
        201,
    );
    let path = format!("/api/v4/projects/{}", project["id"]);
    let route = format!("{path}/integrations/irker");
    let mut fields = json!({
        "server_host":"127.0.0.1","server_port":address.port().to_string(),
        "default_irc_uri":"ircs://irc.invalid:6697/","recipients":"#releases test,isnick"
    });
    let mut bad = fields.clone();
    bad["server_host"] = json!("127.0.0.2");
    api(&base, &route, &owner, "PUT", Some(bad), 400);
    let saved = api(&base, &route, &owner, "PUT", Some(fields.clone()), 200);
    fields["server_port"] = json!(address.port());
    fields["colorize_messages"] = Value::Null;
    assert_eq!(saved["properties"], fields);
    api(
        &base,
        &format!("{path}/repository/files/demo.txt"),
        &owner,
        "POST",
        Some(json!({
            "content":"fixture","branch":"main","commit_message":"Add fixture\n\nPrivate body"
        })),
        201,
    );
    let (mut client, _) = wait_for(15, "the irker connection", || listener.accept().ok());
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut body = String::new();
    client.read_to_string(&mut body).unwrap();
    assert!(body.ends_with('\n'));
    assert!(!body.contains("Private body"));
    let messages: Vec<Value> = body
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(messages.len(), 3);
    for line in &messages {
        assert_eq!(
            line["to"],
            json!([
                "ircs://irc.invalid:6697/#releases",
                "ircs://irc.invalid:6697/test,isnick"
            ])
        );
    }
    assert!(messages[0]["privmsg"].is_null());
    assert!(
        messages[1]["privmsg"]
            .as_str()
            .unwrap()
            .contains("pushed 1 new commit to main:")
    );
    assert!(
        messages[2]["privmsg"]
            .as_str()
            .unwrap()
            .ends_with("(1 file): Add fixture")
    );
}
