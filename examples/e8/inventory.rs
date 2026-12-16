//! Report each pinned CE contract once, even when no workload exercises it.
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn catalogs() -> BTreeMap<String, Vec<String>> {
    // tools/e8/contract-ids.sh extracts the identifiers from the pinned #11 captures.
    let mut ids: BTreeMap<String, Vec<String>> = serde_json::from_str(include_str!(
        "../../tests/fixtures/ce-19.6.2/ce-19.6.2-contract-ids.json"
    ))
    .unwrap();
    let rest: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/ce-19.6.2/ce-19.6.2-registered-routes.json"
    ))
    .unwrap();
    let routes = rest["routes"].as_array().unwrap().iter().map(|pair| {
        format!(
            "{} {}",
            pair[0].as_str().unwrap(),
            pair[1].as_str().unwrap()
        )
    });
    ids.insert("rest".into(), routes.collect());
    // A Guest view and an Owner view can have the same URL.
    let web = include_str!("../../tests/fixtures/ce-19.6.2/ce-web-routes.tsv")
        .lines()
        .skip(1)
        .map(|line| {
            let (family, rest) = line.split_once('\t').unwrap();
            let (state, _) = rest.split_once('\t').unwrap();
            format!("{family}/{state}")
        });
    ids.insert("web".into(), web.collect());
    ids
}

pub(super) fn summarize(
    mappings: &Value,
    cases: &Value,
    extra: &Value,
    failures: &mut Vec<String>,
) -> Value {
    let mut inventory = json!({});
    for (name, ids) in catalogs() {
        let links = &mappings[&name];
        let mut contracts = json!({});
        for id in ids {
            contracts[id] = json!({"A":"missing","B":"missing"});
        }
        for link in links.as_array().unwrap() {
            let id = link[0].as_str().unwrap();
            let scenario = link[1].as_str().unwrap();
            let Some(contract) = contracts.get_mut(id) else {
                failures.push(format!("unknown {name} contract {id}"));
                continue;
            };
            if contract.get("scenario").is_some() {
                failures.push(format!("duplicate {name} contract {id}"));
                *contract = json!({"scenario":null,"A":"failed","B":"failed"});
                continue;
            }
            contract["scenario"] = json!(scenario);
            for key in ["A", "B"] {
                let result = cases[scenario][key]
                    .as_str()
                    .or_else(|| extra[key][scenario].as_str());
                contract[key] = match result {
                    Some(status @ ("covered" | "failed" | "skipped")) => json!(status),
                    _ => {
                        failures.push(format!(
                            "{key}: missing verdict for {name} {id} ({scenario})"
                        ));
                        json!("failed")
                    }
                };
            }
        }
        let entries = contracts.as_object().unwrap();
        let mut group = json!({"total":entries.len(),"mappings":links});
        for key in ["A", "B"] {
            let mut counts = json!({"covered":0,"failed":0,"skipped":0,"missing":0});
            for contract in entries.values() {
                let status = contract[key].as_str().unwrap();
                counts[status] = json!(counts[status].as_u64().unwrap() + 1);
            }
            group[key] = counts;
        }
        group["unmapped"] = group["A"]["missing"].clone();
        group["contracts"] = contracts;
        inventory[name] = group;
    }
    inventory
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::collections::BTreeSet;

    #[test]
    fn identifiers_match_the_pinned_ce_captures() {
        let ids = catalogs();
        for (name, rows) in &ids {
            assert_eq!(
                rows.iter().collect::<BTreeSet<_>>().len(),
                rows.len(),
                "{name}"
            );
        }
        let gql: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/ce-19.6.2/ce-graphql-19.6.2.json"
        ))
        .unwrap();
        assert_eq!(gql["totals"]["operations"], ids["graphql_operations"].len());
        for kind in ["Query", "Mutation", "Subscription"] {
            let prefix = format!("{kind}.");
            let n = ids["graphql_roots"]
                .iter()
                .filter(|id| id.starts_with(&prefix))
                .count();
            assert_eq!(gql["roots"][kind.to_lowercase()]["ce"], n);
        }
        let qa: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/ce-19.6.2/ce-qa-19.6.2.json"
        ))
        .unwrap();
        assert_eq!(qa["counts"]["declared"], ids["qa"].len());
        let digest = Sha256::digest(ids["qa"].join("\n") + "\n");
        assert_eq!(qa["declaration_ids_sha256"], format!("{digest:x}"));
    }

    #[test]
    fn exact_contracts_keep_their_own_verdict_in_each_round() {
        let mut mappings = json!({
            "rest":[["GET /user","read"]], "web":[["sign-in/form","ui"]],
            "graphql_operations":[], "graphql_roots":[], "qa":[]
        });
        let cases = json!({"ui":{"A":"covered","B":"skipped"}});
        let extra = json!({"A":{"read":"failed"},"B":{"read":"covered"}});
        let mut failures = vec![];
        let groups = summarize(&mappings, &cases, &extra, &mut failures);
        assert!(failures.is_empty());
        assert_eq!(groups["web"]["contracts"]["sign-in/form"]["B"], "skipped");
        assert_eq!(
            groups["web"]["contracts"]["sign-in/register"]["A"],
            "missing"
        );
        assert_eq!(groups["rest"]["contracts"]["GET /user"]["A"], "failed");
        assert_eq!(groups["rest"]["B"]["covered"], 1);
        assert_eq!(
            groups["graphql_operations"]["contracts"]["workItemUpdate"]["B"],
            "missing"
        );

        mappings["rest"] = json!([
            ["GET /user", "read"],
            ["GET /user", "ui"],
            ["GET /unknown", "ui"]
        ]);
        let invalid = summarize(&mappings, &cases, &extra, &mut failures);
        assert_eq!(failures.len(), 2);
        assert_eq!(invalid["rest"]["B"]["covered"], 0);
        assert_eq!(invalid["rest"]["unmapped"], groups["rest"]["unmapped"]);
    }
}
