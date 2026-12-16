use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Deserializer, de};
use std::collections::BTreeMap;
use yaml_serde::Value;

use super::rule_paths::{Changes, ComparisonCache, Exists, Files, ProjectContext, TreeCache};
use super::{delayed, rule_expression};
use crate::{App, repository::Repo};

#[derive(Deserialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(super) enum When {
    Always,
    Never,
    Manual,
    Delayed,
    OnSuccess,
    OnFailure,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Workflow {
    #[serde(deserialize_with = "deserialize")]
    pub rules: Vec<Rule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rule {
    #[serde(rename = "if")]
    condition: Option<String>,
    pub when: Option<When>,
    #[serde(default, deserialize_with = "delayed::deserialize")]
    start_in: Option<Value>,
    pub allow_failure: Option<bool>,
    changes: Option<Changes>,
    exists: Option<Exists>,
    #[serde(default)]
    pub variables: BTreeMap<String, String>,
    #[serde(skip)]
    clauses: Vec<Clause>,
}

impl Rule {
    pub(super) fn delay(&self, prefix: &str, workflow: bool) -> Result<Option<f64>> {
        if workflow && self.when == Some(When::Delayed) {
            return Err(
                delayed::Invalid(vec![format!("{prefix} when unknown value: delayed")]).into(),
            );
        }
        delayed::rule_delay(
            prefix,
            self.when == Some(When::Delayed),
            self.start_in.as_ref(),
        )
    }
}

fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Rule>, D::Error> {
    Vec::<Value>::deserialize(deserializer)?
        .into_iter()
        .map(decode)
        .collect()
}

pub(super) fn deserialize_optional<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<Rule>>, D::Error> {
    Option::<Vec<Value>>::deserialize(deserializer)?
        .map(|values| values.into_iter().map(decode).collect())
        .transpose()
}

fn decode<E: de::Error>(value: Value) -> Result<Rule, E> {
    let clauses = condition_order(&value);
    let mut rule: Rule = yaml_serde::from_value(value).map_err(E::custom)?;
    rule.clauses = clauses;
    Ok(rule)
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum IncludeWhen {
    Always,
    Never,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct IncludeRule {
    #[serde(rename = "if")]
    condition: Option<String>,
    when: Option<IncludeWhen>,
    pub changes: Option<Changes>,
    pub exists: Option<Exists>,
    #[serde(skip)]
    pub clauses: Vec<Clause>,
}

pub(super) enum Clause {
    If,
    Changes,
    Exists,
}

fn condition_order(entry: &Value) -> Vec<Clause> {
    entry
        .as_mapping()
        .into_iter()
        .flat_map(|mapping| mapping.keys())
        .filter_map(|key| match key.as_str()? {
            "if" => Some(Clause::If),
            "changes" => Some(Clause::Changes),
            "exists" => Some(Clause::Exists),
            _ => None,
        })
        .collect()
}

impl IncludeRule {
    pub fn parse_list(raw: Value) -> Result<Vec<Self>> {
        let Value::Sequence(entries) = raw else {
            bail!("invalid include:rules entries");
        };
        entries
            .into_iter()
            .map(|entry| {
                let clauses = condition_order(&entry);
                let mut rule: Self = yaml_serde::from_value(entry)
                    .map_err(|_| anyhow::anyhow!("invalid include:rules entries"))?;
                rule.clauses = clauses;
                Ok(rule)
            })
            .collect()
    }

    pub fn needs_variables(&self) -> bool {
        self.condition.is_some() || self.changes.is_some() || self.exists.is_some()
    }

    pub fn conditions(rules: &[Self], variables: &BTreeMap<&str, &str>) -> Result<Vec<bool>> {
        ensure!(
            !rules.is_empty() && rules.len() <= 128,
            "invalid include:rules list size"
        );
        rules
            .iter()
            .map(|rule| {
                ensure!(
                    rule.needs_variables() || rule.when.is_some(),
                    "empty include:rules entry"
                );
                if let Some(changes) = &rule.changes {
                    changes.validate_config()?;
                }
                if let Some(exists) = &rule.exists {
                    exists.validate_config()?;
                }
                match &rule.condition {
                    Some(expression) => rule_expression::evaluate(expression, variables),
                    None => Ok(true),
                }
            })
            .collect()
    }

    pub fn enabled(&self) -> bool {
        !matches!(self.when, Some(IncludeWhen::Never))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Evaluation<'a> {
    pub app: &'a App,
    pub actor: &'a str,
    pub repo: &'a Repo,
    pub sha: &'a str,
    pub files: &'a Files,
}

#[derive(Default)]
pub(super) struct Caches {
    comparisons: ComparisonCache,
    trees: TreeCache,
}

pub(super) async fn selected<'a>(
    rules: &'a [Rule],
    variables: &BTreeMap<&str, &str>,
    evaluation: Option<Evaluation<'_>>,
    caches: &mut Caches,
    mut db: Option<&mut sqlx::PgConnection>,
    workflow: bool,
) -> Result<Option<&'a Rule>> {
    ensure!(
        !rules.is_empty() && rules.len() <= 128,
        "invalid CI rule list size"
    );
    let mut matched = None;
    'rules: for rule in rules {
        if workflow {
            ensure!(
                matches!(rule.when, None | Some(When::Always | When::Never))
                    && rule.allow_failure.is_none(),
                "unsupported workflow rule attributes"
            );
        }
        ensure!(
            rule.variables.len() <= 256
                && rule.variables.iter().all(|(key, value)| {
                    super::valid_variable_key(key) && value.len() <= 10_000 && !value.contains('\0')
                }),
            "invalid CI rule variables"
        );
        let expression = match &rule.condition {
            Some(expression) => rule_expression::evaluate(expression, variables)?,
            None => true,
        };
        if let Some(changes) = &rule.changes {
            changes.validate(variables)?;
        }
        if let Some(paths) = &rule.exists {
            paths.validate(variables)?;
        }
        let Some(evaluation) = evaluation.filter(|_| matched.is_none()) else {
            continue;
        };
        for clause in &rule.clauses {
            let satisfied = match (clause, &rule.changes, &rule.exists) {
                (Clause::If, _, _) => expression,
                (Clause::Changes, Some(changes), _) => {
                    changes
                        .matches(
                            variables,
                            evaluation.files,
                            evaluation.repo,
                            Some(evaluation.sha),
                            &mut caches.comparisons,
                        )
                        .await?
                }
                (Clause::Exists, _, Some(paths)) => {
                    paths
                        .matches(
                            variables,
                            Some(evaluation.files),
                            ProjectContext {
                                app: evaluation.app,
                                actor: evaluation.actor,
                                db: db.as_deref_mut(),
                                diagnostic_prefix: "",
                            },
                            &mut caches.trees,
                        )
                        .await?
                }
                _ => true,
            };
            if !satisfied {
                continue 'rules;
            }
        }
        matched = Some(rule);
    }
    Ok(matched)
}
