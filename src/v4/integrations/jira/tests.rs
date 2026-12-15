use super::*;
use std::cell::RefCell;

fn fixture() -> Value {
    json!({"url":"http://127.0.0.1:3333/ui","api_url":"http://127.0.0.1:3333/api","password":"synthetic","jira_auth_type":1,"jira_issue_transition_id":"5;11,20"})
}

#[test]
fn web_links_preserve_prefix_but_extract_only_the_issue() {
    let mut fields = fixture();
    fields["jira_issue_prefix"] = json!("Jira# ");
    let links = Links::new(&fields).unwrap();
    let hits: Vec<_> = links
        .references("TASK-1 Jira# TASK-234suffix Jira# A-1")
        .map(|(m, key)| (m.as_str(), key))
        .collect();
    assert_eq!(hits, [("Jira# TASK-234", "TASK-234")]);
    let url = links.issue_url(hits[0].1).unwrap();
    assert!(url.starts_with("http://127.0.0.1:3333/ui/browse/TASK-234?atlOrigin="));
    assert!(!url.contains("synthetic"));
    assert!(links.issue_url("..").is_none());
    assert!(
        links
            .new_issue
            .contains("/ui/secure/CreateIssue!default.jspa?atlOrigin=")
    );
}

#[test]
fn normalize_auth_and_project_keys() {
    let mut fields = fixture();
    fields["project_keys"] = json!([" WEB ", "QA", "WEB", ""]);
    normalize(&mut fields).unwrap();
    assert_eq!(fields["project_keys"], json!(["WEB", "QA"]));
    assert_eq!(fields["issues_enabled"], false);
    fields["jira_auth_type"] = json!(0);
    assert!(normalize(&mut fields).is_err());
    fields["username"] = json!("tester");
    normalize(&mut fields).unwrap();
    fields["jira_auth_type"] = json!(2);
    fields["api_url"] = Value::Null;
    assert!(normalize(&mut fields).is_err());
}

// Model the issue response separately from the REST endpoint on purpose.
// Jira's self links must not choose the destination of child requests.
#[derive(Default)]
struct Fixture {
    writes: RefCell<Vec<(String, Value)>>,
    reject_second: bool,
    duplicate: bool,
    available: Option<Value>,
    workflow: Option<Value>,
}
impl Transport for Fixture {
    async fn send(&self, url: Url, _auth: &str, request: Request) -> Result<Value> {
        assert_eq!(url.origin().ascii_serialization(), "http://127.0.0.1:3333");
        if url.path() == "/api/rest/api/2/serverInfo" {
            return Ok(json!({"deploymentType":"Cloud"}));
        }
        if url.path() == "/api/rest/api/2/myself" {
            return Ok(json!({"name":"tester"}));
        }
        assert!(url.path().starts_with("/api/rest/api/2/issue/"));
        let path = url.path().strip_prefix("/api/rest/api/2/issue/").unwrap();
        match request {
            Request::Get if path == "TASK-1" => {
                let resolution = if self.writes.borrow().is_empty() {
                    Value::Null
                } else {
                    json!({"name":"Done"})
                };
                let mut issue = json!({"id":"546","key":"TASK-1","self":"http://127.0.0.1:4444/ignored","fields":{"resolution":resolution}});
                if let Some(steps) = &self.available
                    && self.writes.borrow().is_empty()
                {
                    assert_eq!(url.query(), Some("expand=transitions"));
                    issue["transitions"] = steps.clone();
                }
                Ok(issue)
            }
            Request::Get if path == "546/transitions" => Ok(json!({"transitions":self.workflow})),
            Request::Get if path == "546/remotelink" => Ok(if self.duplicate {
                json!([{"id":"7","self":"http://127.0.0.1:4444/ignored","object":{"url":"http://127.0.0.1:3444/source"}}])
            } else {
                json!([])
            }),
            Request::Get => bail!("unexpected read"),
            Request::Post(data) => {
                if self.reject_second && data["transition"]["id"] == "11" {
                    bail!("rejected");
                }
                self.writes.borrow_mut().push((path.into(), data));
                Ok(Value::Null)
            }
            Request::Put(data) => {
                assert_eq!(path, "546/remotelink/7");
                self.writes.borrow_mut().push((path.into(), data));
                Ok(Value::Null)
            }
        }
    }
}

#[tokio::test]
async fn closing_resolves_existing_link_only_after_all_transitions() {
    let mut client = Client::new(&fixture(), &json!({})).unwrap();
    let url = "http://127.0.0.1:3444/source";
    let icon = "http://127.0.0.1:3444/icon";
    let http = Fixture {
        reject_second: true,
        ..Default::default()
    };
    assert!(
        client
            .close(&http, "TASK-1", "abc", url, icon)
            .await
            .is_err()
    );
    assert_eq!(http.writes.borrow().len(), 1);
    let http = Fixture {
        duplicate: true,
        workflow: Some(json!([{"id":"11"}])),
        ..Default::default()
    };
    client
        .close(&http, "TASK-1", "abc", url, icon)
        .await
        .unwrap();
    let writes = http.writes.borrow();
    // The failed previous attempt committed step 5. Only 11 and 20 remain.
    assert_eq!(writes.len(), 3);
    for ((path, data), id) in writes[..2].iter().zip(["11", "20"]) {
        assert_eq!(path, "546/transitions");
        assert_eq!(data["transition"]["id"], id);
    }
    assert_eq!(writes[2].0, "546/remotelink/7");
    assert_eq!(writes[2].1["object"]["status"]["resolved"], true);
}

#[tokio::test]
async fn retry_checks_the_available_workflow_after_an_ambiguous_intermediate_write() {
    for (available, expected) in [
        (json!([{"id":"20"}]), vec!["20"]),
        (json!([{"id":11},{"id":"20"}]), vec!["11", "20"]),
        (json!([{"id":"11"}]), vec!["11", "20"]),
        (json!([{"id":"947"}]), vec!["20"]),
    ] {
        let mut client = Client::new(&fixture(), &json!({})).unwrap();
        let url = "http://127.0.0.1:3444/source";
        let http = Fixture {
            reject_second: true,
            ..Default::default()
        };
        assert!(
            client
                .close(&http, "TASK-1", "abc", url, "icon")
                .await
                .is_err()
        );
        let progress = serde_json::to_value(client.progress).unwrap();
        let mut retry = Client::new(&fixture(), &json!({})).unwrap();
        retry.progress = serde_json::from_value(progress).unwrap();
        let http = Fixture {
            available: Some(available),
            workflow: Some(json!([{"id":"20"}])),
            duplicate: true,
            ..Default::default()
        };
        retry
            .close(&http, "TASK-1", "abc", url, "icon")
            .await
            .unwrap();
        let writes = http.writes.borrow();
        let steps: Vec<_> = writes
            .iter()
            .filter_map(|(_, data)| data["transition"]["id"].as_str())
            .collect();
        assert_eq!(steps, expected);
        assert_eq!(writes.last().unwrap().0, "546/remotelink/7");
    }
}

#[tokio::test]
async fn jira_connection_test_and_instance_type_are_read_only() {
    let client = Client::new(&fixture(), &json!({})).unwrap();
    let http = Fixture::default();
    assert_eq!(client.deployment(&http).await, "cloud");
    client.test_connection(&http).await.unwrap();
    assert!(http.writes.borrow().is_empty());
}
