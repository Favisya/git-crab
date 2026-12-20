use super::{Postgres, checked, request, serve};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::io::Write;

#[test]
#[ignore = "requires local PostgreSQL executables, Git and curl"]
fn original_work_item_collection_paginates_and_titles_follow_visibility() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let postgres = Postgres::start(root);
    let token = checked(postgres.forge().args(["create-user", "owner"]));
    let token = std::str::from_utf8(&token).unwrap().trim();
    let credential = STANDARD.encode(format!("owner:{token}"));
    let mut headers = tempfile::NamedTempFile::new_in(root).unwrap();
    writeln!(headers, "Authorization: Basic {credential}").unwrap();
    let owner = format!("@{}", headers.path().display());
    let (_server, base) = serve(postgres.forge(), root);
    let create = |path: &str, data: Value| {
        let payload = data.to_string();
        let (status, body) = request(&base, path, &["-H", &owner, "--json", &payload]);
        assert_eq!(status, 201, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let project = create(
        "/api/v4/projects",
        json!({"name":"work-items","visibility":"public","initialize_with_readme":true}),
    );
    let project_id = project["id"].as_i64().unwrap();
    let issues = format!("/api/v4/projects/{project_id}/issues");
    let first = create(
        &issues,
        json!({"title":"Alpha <draft>","start_date":"2026-12-09","due_date":"2026-12-10"}),
    );
    let second = create(&issues, json!({"title":"Beta","issue_type":"task"}));
    create(
        &issues,
        json!({"title":"Gamma confidential","confidential":true}),
    );
    let list = "/api/v4/namespaces/owner%2Fwork-items/-/work_items?fields=namespace,title_html,web_path,state,work_item_type&features=start_and_due_date&order_by=due_date&sort=asc&per_page=1";
    let header_file = root.join("work-items-headers");
    let read = |url: &str, auth: bool| {
        let mut args = vec!["-D", header_file.to_str().unwrap()];
        if auth {
            args.extend(["-H", &owner]);
        }
        let (status, body) = request(&base, url, &args);
        assert_eq!(status, 200, "{body}");
        (
            serde_json::from_str::<Value>(&body).unwrap(),
            std::fs::read_to_string(&header_file).unwrap(),
        )
    };
    fn cursor(headers: &str, name: &str) -> Option<String> {
        headers.lines().find_map(|line| {
            let (field, value) = line.split_once(':')?;
            field
                .eq_ignore_ascii_case(name)
                .then(|| value.trim().to_owned())
        })
    }
    let (page, headers) = read(list, false);
    assert_eq!(page[0]["id"], first["id"]);
    assert_eq!(
        page[0]["global_id"],
        format!("gid://gitlab/WorkItem/{}", first["id"])
    );
    assert_eq!(page[0]["title_html"], "Alpha &lt;draft&gt;");
    assert_eq!(page[0]["namespace"]["id"], project_id);
    assert_eq!(page[0]["web_path"], "/owner/work-items/-/work_items/1");
    assert_eq!(
        page[0]["features"]["start_and_due_date"],
        json!({"start_date":"2026-12-09","due_date":"2026-12-10"})
    );
    assert!(cursor(&headers, "x-prev-cursor").is_none());
    let next = cursor(&headers, "x-next-cursor").unwrap();
    let (page, headers) = read(&format!("{list}&cursor={next}"), false);
    assert_eq!(page[0]["id"], second["id"]);
    assert_eq!(page[0]["work_item_type"]["id"], 5);
    assert!(cursor(&headers, "x-next-cursor").is_none());
    let prev = cursor(&headers, "x-prev-cursor").unwrap();
    assert_eq!(
        read(&format!("{list}&cursor={prev}"), false).0[0]["id"],
        first["id"]
    );
    assert_eq!(
        read(&format!("{list}&work_item_type_ids%5B%5D=5"), false).0[0]["id"],
        second["id"]
    );
    assert_eq!(
        read(&format!("{list}&confidential=true"), true).0[0]["title"],
        "Gamma confidential"
    );
    assert_eq!(
        read(&format!("{list}&confidential=true"), false).0,
        json!([])
    );
    assert_eq!(
        request(&base, &format!("{list}&cursor=invalid"), &[]).0,
        400
    );
    let query = json!({
        "query":"query getWorkItemsCountOnly($fullPath: ID!, $state: IssuableState, $types: [WorkItemsTypeID!]) {
            namespace(fullPath:$fullPath) {
                id name
                workItems(state:$state,workItemTypeIds:$types) {
                    count(limit: 100) limited: count(limit: 1) total: count
                }
                workItemTypes { nodes {
                    name canUserCreateItems isServiceDesk visibleInSettings
                    supportedConversionTypes { name }
                    widgetDefinitions { type ... on WorkItemWidgetDefinitionHierarchy {
                        allowedParentTypes { nodes { name } }
                        allowedChildTypes { nodes { name } }
                    } }
                } }
            }
        }",
        "variables":{"fullPath":"owner/work-items","state":"opened","types":null}
    }).to_string();
    for (actor, expected) in [(None, 2), (Some(owner.as_str()), 3)] {
        let mut args = vec!["--json", &query];
        if let Some(actor) = actor {
            args.extend(["-H", actor]);
        }
        let (status, body) = request(&base, "/api/graphql", &args);
        assert_eq!(status, 200, "{body}");
        let graph: Value = serde_json::from_str(&body).unwrap();
        assert!(graph.get("errors").is_none(), "{graph}");
        assert_eq!(graph["data"]["namespace"]["workItems"]["count"], expected);
        assert_eq!(graph["data"]["namespace"]["workItems"]["total"], expected);
        assert_eq!(graph["data"]["namespace"]["workItems"]["limited"], 2);
        let types = graph["data"]["namespace"]["workItemTypes"]["nodes"]
            .as_array()
            .unwrap();
        let names = |rows: &Value| {
            rows.as_array()
                .unwrap()
                .iter()
                .map(|row| row["name"].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(types.len(), 4);
        assert_eq!(types[3]["name"], "Ticket");
        assert_eq!(types[3]["isServiceDesk"], true);
        assert_eq!(types[3]["canUserCreateItems"], false);
        assert!(types.iter().all(|kind| kind["visibleInSettings"] == true));
        assert_eq!(
            names(&types[1]["supportedConversionTypes"]),
            ["Incident", "Task"]
        );
        let hierarchy = types[2]["widgetDefinitions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["type"] == "HIERARCHY")
            .unwrap();
        assert_eq!(
            names(&hierarchy["allowedParentTypes"]["nodes"]),
            ["Incident", "Issue", "Ticket"]
        );
        assert_eq!(hierarchy["allowedChildTypes"]["nodes"], json!([]));
    }
}
