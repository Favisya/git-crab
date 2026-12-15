use super::{Binding, Gateway, ce_uri, pilot_response, post, send, with_ce_headers};
use axum::{
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) const OPERATION: &str = "getPipelineNeeds";
const QUERY: &str = "query getPipelineNeeds($projectPath: ID!, $iid: ID!) {
  currentUser { id username }
  project(fullPath: $projectPath) {
    id fullPath __typename
    pipeline(iid: $iid) {
      id sha __typename
      stages { __typename nodes { id __typename groups { __typename nodes {
        id __typename jobs { __typename nodes { id name schedulingType __typename
          needs { __typename nodes { id name __typename } }
        } }
      } } } }
    }
  }
}";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    ce_iid: i64,
    forge_iid: i64,
    forge_pipeline_id: i64,
    forge_user_id: i64,
}

impl Config {
    pub(super) fn valid(&self) -> bool {
        self.ce_iid > 0
            && self.forge_iid > 0
            && self.forge_pipeline_id > 0
            && self.forge_user_id > 0
    }

    pub(super) fn matches_iid(&self, iid: &Value) -> bool {
        iid.as_i64() == Some(self.ce_iid)
            || iid
                .as_str()
                .is_some_and(|text| text == self.ce_iid.to_string())
    }
}

fn paired_nodes<'a>(
    ce: &'a mut Value,
    forge: &'a Value,
    list: &str,
) -> Result<impl Iterator<Item = (&'a mut Value, &'a Value)>, StatusCode> {
    let ce_nodes = ce
        .get_mut(list)
        .and_then(|list| list.get_mut("nodes"))
        .and_then(Value::as_array_mut)
        .ok_or(StatusCode::FORBIDDEN)?;
    let forge_nodes = forge[list]["nodes"]
        .as_array()
        .ok_or(StatusCode::FORBIDDEN)?;
    if ce_nodes.len() != forge_nodes.len() {
        return Err(StatusCode::CONFLICT);
    }
    Ok(ce_nodes.iter_mut().zip(forge_nodes))
}

fn transfer(ce: &mut Value, forge: &Value) -> Result<(), StatusCode> {
    // Apollo also uses these CE IDs for the independent pipeline details query.
    for (ce_stage, forge_stage) in paired_nodes(ce, forge, "stages")? {
        for (ce_group, forge_group) in paired_nodes(ce_stage, forge_stage, "groups")? {
            for (ce_job, forge_job) in paired_nodes(ce_group, forge_group, "jobs")? {
                if ce_job["name"].as_str().is_none() || ce_job["name"] != forge_job["name"] {
                    return Err(StatusCode::CONFLICT);
                }
                let original = ce_job
                    .pointer_mut("/needs/nodes")
                    .and_then(Value::as_array_mut)
                    .ok_or(StatusCode::FORBIDDEN)?;
                let dependencies = forge_job["needs"]["nodes"]
                    .as_array()
                    .ok_or(StatusCode::BAD_GATEWAY)?;
                *original = dependencies
                    .iter()
                    .map(|need| {
                        original
                            .iter()
                            .find(|old| old["name"] == need["name"])
                            .unwrap_or(need)
                            .clone()
                    })
                    .collect();
                ce_job["schedulingType"] = forge_job["schedulingType"].clone();
            }
        }
    }
    Ok(())
}

impl Binding {
    pub(super) async fn graph_needs(
        &self,
        gateway: &Gateway,
        headers: &HeaderMap,
        config: &Config,
    ) -> Result<Response, StatusCode> {
        if !headers.contains_key(header::COOKIE) {
            return Err(StatusCode::FORBIDDEN);
        }
        let query = |iid: i64| {
            json!({
                "query": QUERY, "operationName": OPERATION,
                "variables": {"projectPath": self.project, "iid": iid.to_string()},
            })
        };
        let mut ce = send(
            gateway,
            with_ce_headers(
                post(ce_uri(gateway, "/api/graphql")?, &query(config.ce_iid)),
                headers,
            ),
        )
        .await?;
        let actor = &ce["data"]["currentUser"];
        let project = &ce["data"]["project"];
        if ce.get("errors").is_some()
            || actor["id"] != self.ce_user
            || actor["username"] != self.username
            || project["id"] != self.ce_project
            || project["fullPath"] != self.project
            || project["pipeline"]["stages"]["nodes"].as_array().is_none()
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let mut request = post(self.forge.clone(), &query(config.forge_iid));
        request
            .headers_mut()
            .insert("private-token", self.token.clone());
        let forge = send(gateway, request).await?;
        let actor = &forge["data"]["currentUser"];
        let project = &forge["data"]["project"];
        let pipeline = &project["pipeline"];
        if forge.get("errors").is_some()
            || actor["id"] != format!("gid://gitlab/User/{}", config.forge_user_id)
            || actor["username"] != self.username
            || project["id"] != format!("gid://gitlab/Project/{}", self.forge_project_id)
            || project["fullPath"] != self.project
            || pipeline["id"] != format!("gid://gitlab/Ci::Pipeline/{}", config.forge_pipeline_id)
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let mut project = ce["data"]["project"].take();
        if pipeline["sha"].as_str().is_none() || project["pipeline"]["sha"] != pipeline["sha"] {
            return Err(StatusCode::CONFLICT);
        }
        transfer(&mut project["pipeline"], pipeline)?;
        project
            .as_object_mut()
            .ok_or(StatusCode::BAD_GATEWAY)?
            .remove("fullPath");
        project["pipeline"]
            .as_object_mut()
            .ok_or(StatusCode::BAD_GATEWAY)?
            .remove("sha");
        Ok(pilot_response(
            json!({"data": {"project": project}}),
            "forge-pipeline-needs",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(job: Value) -> Value {
        json!({"stages": {"nodes": [{"id": "stock-stage", "groups": {"nodes": [
            {"id": "stock-group", "jobs": {"nodes": [job]}}
        ]}}]}})
    }

    #[test]
    fn transfers_the_rust_edges_without_replacing_stock_cache_keys() {
        let mut stock = graph(
            json!({"id":"ce-job","name":"verify","schedulingType":"stage",
            "needs":{"nodes":[{"id":"ce-assemble","name":"assemble"}, {"id":"ce-stale","name":"stale"}]}}),
        );
        let rust = graph(
            json!({"id":"forge-job","name":"verify","schedulingType":"dag",
            "needs":{"nodes":[{"id":"forge-prepare","name":"prepare"}, {"id":"forge-assemble","name":"assemble"}]}}),
        );
        transfer(&mut stock, &rust).unwrap();
        let job = stock
            .pointer("/stages/nodes/0/groups/nodes/0/jobs/nodes/0")
            .unwrap();
        assert_eq!(job["id"], "ce-job");
        assert_eq!(job["schedulingType"], "dag");
        assert_eq!(
            job["needs"]["nodes"],
            json!([
                {"id":"forge-prepare","name":"prepare"}, {"id":"ce-assemble","name":"assemble"}
            ])
        );
        assert_eq!(
            transfer(&mut stock, &graph(json!({"name":"different"}))),
            Err(StatusCode::CONFLICT)
        );
    }
}
