use std::collections::BTreeMap;

use anyhow::{Context, Result};
use yaml_serde::Value;

use super::{
    PipelineSource, Revision,
    composition::{IncludeContext, ReadError, include_variables},
    rule_paths::{ComparisonCache, Files, ProjectContext, Required, TreeCache},
    rules::{Clause, IncludeRule},
};
use crate::{App, repository::Repo};

pub(super) struct Source<'a> {
    pub root: &'a Repo,
    pub tree: Option<(&'a Repo, &'a str)>,
    pub isolated: bool,
    pub root_sha: Option<&'a str>,
}

#[derive(Default)]
pub(super) struct State {
    variables: Option<BTreeMap<String, String>>,
    changed: Option<Files>,
    comparison: ComparisonCache,
    tree: TreeCache,
    pub filtered: bool,
}

impl State {
    pub async fn filter(
        &mut self,
        app: &App,
        context: &mut IncludeContext<'_, '_>,
        source: Source<'_>,
        includes: Vec<Value>,
    ) -> Result<Vec<Value>> {
        let count = includes.len();
        let mut retained = Vec::with_capacity(count);
        for mut include in includes {
            let Some(raw) = include
                .as_mapping_mut()
                .and_then(|entry| entry.remove("rules"))
                .filter(|value| !value.is_null())
            else {
                retained.push(include);
                continue;
            };
            let rules = IncludeRule::parse_list(raw)?;
            if self.variables.is_none()
                && !source.isolated
                && rules.iter().any(IncludeRule::needs_variables)
            {
                self.variables = Some(rule_variables(app, source.root, context).await?);
            }
            let variables = if source.isolated {
                BTreeMap::new()
            } else {
                self.variables
                    .iter()
                    .flat_map(|map| map.iter())
                    .map(|(key, value)| (key.as_str(), value.as_str()))
                    .collect()
            };
            let conditions = IncludeRule::conditions(&rules, &variables)?;
            let no_diff = Files::default();
            'rules: for (rule, expression_matches) in rules.into_iter().zip(conditions) {
                for clause in &rule.clauses {
                    let matched = match (clause, rule.changes.as_ref(), rule.exists.as_ref()) {
                        (Clause::If, _, _) => expression_matches,
                        (Clause::Changes, Some(changes), _) => {
                            let files = if !source.isolated && !changes.has_comparison() {
                                changed_files(&mut self.changed, source.root, context.pipeline)
                                    .await?
                                    .unwrap_or(&no_diff)
                            } else {
                                &no_diff
                            };
                            let sha = context
                                .pipeline
                                .map(|(revision, _)| revision.sha)
                                .or(source.root_sha);
                            changes
                                .matches(&variables, files, source.root, sha, &mut self.comparison)
                                .await?
                        }
                        (Clause::Exists, _, Some(paths)) => {
                            // Keep the one-entry repository tree cache available for either lookup.
                            if paths.has_project() {
                                paths
                                    .matches(
                                        &variables,
                                        None,
                                        ProjectContext {
                                            app,
                                            actor: if source.isolated { "" } else { context.actor },
                                            db: context.db.as_deref_mut(),
                                            diagnostic_prefix: "include:",
                                        },
                                        &mut self.tree,
                                    )
                                    .await?
                            } else {
                                let tree = match source.tree {
                                    Some((repo, sha)) => Some(self.tree.read(repo, sha).await?),
                                    None => None,
                                };
                                paths.matches_local(&variables, tree)?
                            }
                        }
                        _ => true,
                    };
                    if !matched {
                        continue 'rules;
                    }
                }
                if rule.enabled() {
                    retained.push(include);
                }
                break;
            }
        }
        self.filtered |= count != 0 && retained.is_empty();
        Ok(retained)
    }
}

async fn changed_files<'a>(
    cache: &'a mut Option<Files>,
    repo: &Repo,
    pipeline: Option<(&Revision<'_>, PipelineSource)>,
) -> Result<Option<&'a Files>> {
    if cache.is_none()
        && let Some((revision, PipelineSource::Push)) = pipeline
        && !revision.tag
        && revision.before.is_some()
    {
        *cache = Some(
            Required::changes()
                .read(repo, revision.sha, revision.before)
                .await
                .context("read include:rules changed files")?,
        );
    }
    Ok(cache.as_ref())
}

async fn rule_variables(
    app: &App,
    repo: &Repo,
    context: &mut IncludeContext<'_, '_>,
) -> Result<BTreeMap<String, String>> {
    use crate::{
        ci::ExpansionVariable,
        v4::ci_variables::{ExpansionContext, for_expansion, for_rules},
    };

    let mut variables: BTreeMap<_, _> = include_variables(app, repo, context)
        .await?
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect();
    if context.pipeline.is_some() || context.static_lint {
        let mut pooled;
        let db = match context.db.as_deref_mut() {
            Some(db) => db,
            None => {
                pooled = app
                    .db
                    .acquire()
                    .await
                    .map_err(|_| ReadError("open CI include rule context"))?;
                &mut *pooled
            }
        };
        let project = if let Some((revision, _)) = context.pipeline {
            for_rules(app, db, repo, revision).await
        } else {
            for_expansion(
                app,
                db,
                repo,
                context.actor,
                None,
                ExpansionContext::StaticIncludeRules,
            )
            .await
            .map(|variables| {
                variables
                    .into_iter()
                    .filter_map(|(key, value)| match value {
                        ExpansionVariable::Plain(value) => Some((key, value)),
                        ExpansionVariable::Masked => None,
                    })
                    .collect()
            })
        }
        .map_err(|_| ReadError("read CI include rule variables"))?;
        variables.extend(project);
    }
    if let Some(overrides) = context.overrides {
        variables.extend(overrides.clone());
    }
    Ok(variables)
}
