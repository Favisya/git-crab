use super::{
    PipelineSource, Revision, RuleContext, composition, config, rule_environment,
    rule_paths::JobRegexpSyntax,
};
use crate::{
    App,
    access::{WebResult, internal},
    repository::Repo,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::LazyLock};
use url::Url;

pub(crate) fn invalid(message: &str, jobs: bool) -> Value {
    let mut body =
        json!({"valid":false,"errors":[message],"warnings":[],"merged_yaml":null,"includes":null});
    if jobs {
        body["jobs"] = json!([]);
    }
    body
}

fn submitted_yaml_error(content: Option<&str>, error: &anyhow::Error) -> Option<String> {
    let content = content?;
    let yaml = error.downcast_ref::<yaml_serde::Error>()?;
    // Match the parse error from the submitted stream before formatting it as a root error.
    let submitted = yaml_serde::Deserializer::from_str(content)
        .take(2)
        .find_map(|document| yaml_serde::Value::deserialize(document).err())?;
    if submitted.to_string() != yaml.to_string() {
        return None;
    }

    // GitLab's MultiDocYaml loads each document separately, so locations reset after `---`.
    static DIVIDER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?m)^---(?-u:\s)+").expect("fixed CI YAML divider"));
    let relative = DIVIDER.find(content).and_then(|_| {
        DIVIDER
            .splitn(content, 3)
            .find_map(|document| yaml_serde::from_str::<yaml_serde::Value>(document).err())
    });
    let yaml = relative.as_ref().unwrap_or(yaml);
    let message = yaml.to_string();
    let mark = yaml.location()?;
    let mark = format!(" at line {} column {}, ", mark.line(), mark.column());
    let (problem, context) = message.split_once(&mark)?;
    let (context, start) = context.rsplit_once(" at line ")?;
    if !matches!(
        context,
        "while parsing a flow sequence" | "while parsing a flow mapping"
    ) {
        return None;
    }
    // GitLab reports the opening delimiter, while the YAML parser also shows where parsing failed.
    Some(format!("(): {problem} {context} at line {start}"))
}

fn submitted_job_regexp_error(content: Option<&str>, error: &anyhow::Error) -> Option<String> {
    let content = content?;
    let error = error.downcast_ref::<JobRegexpSyntax>()?;
    let syntax = &error.syntax;
    // Only echo a value the requester submitted literally, never an expanded input or variable.
    let literal = yaml_serde::Deserializer::from_str(content)
        .take(2)
        .filter_map(|document| yaml_serde::Value::deserialize(document).ok())
        .any(|document| {
            document
                .get(error.job.as_str())
                .and_then(|job| job.get("rules"))
                .and_then(yaml_serde::Value::as_sequence)
                .is_some_and(|rules| {
                    rules.iter().any(|rule| {
                        rule.get(syntax.rule)
                            .and_then(|condition| condition.get("regexp"))
                            .and_then(yaml_serde::Value::as_str)
                            == Some(syntax.pattern.as_str())
                    })
                })
        });
    literal.then(|| {
        format!(
            "jobs:{}:rules:rule:{} regexp is invalid: {}: /{}/",
            error.job, syntax.rule, syntax.diagnostic, syntax.pattern,
        )
    })
}

#[cfg(test)]
#[test]
fn displays_only_submitted_literal_job_regexps_in_diagnostics() {
    let rule: super::rule_paths::Exists = yaml_serde::from_str("regexp: 'private-value['").unwrap();
    let error = JobRegexpSyntax {
        job: "probe".into(),
        syntax: rule.validate_config().unwrap_err().downcast().unwrap(),
    }
    .into();
    let literal = "probe:\n  rules:\n    - exists: {regexp: 'private-value['}\n";
    assert_eq!(
        submitted_job_regexp_error(Some(literal), &error).as_deref(),
        Some(
            "jobs:probe:rules:rule:exists regexp is invalid: premature end of char-class: /private-value[/"
        ),
    );
    let substituted = "probe:\n  rules:\n    - exists: {regexp: '$[[ inputs.sample ]]'}\n";
    assert!(submitted_job_regexp_error(Some(substituted), &error).is_none());
    assert!(!error.to_string().contains("private-value"));
}

fn describe_job(job: &config::Job, dry: bool) -> Value {
    let (before, script) = job.script.split_at(job.before_len);
    let mut fields = json!({"name": job.name, "stage":job.stage, "before_script":before, "script":script,
        "after_script":job.after, "tag_list":job.tags, "environment":job.environment.as_ref().map(|env| &env.name),
        "when":if job.manual {"manual"} else if job.delayed_seconds.is_some() {"delayed"} else {job.run_when},
        "allow_failure":job.allow_failure});
    if !dry {
        fields["only"] = json!({"refs":["branches","tags"]});
        fields["except"] = Value::Null;
        let local_needs = job.configured_needs.as_ref().and_then(|needs| {
            let local: Vec<_> = needs.iter().filter_map(super::needs::Need::options)
                .map(|(name, optional, artifacts)| json!({"name":name,"optional":optional,"artifacts":artifacts}))
                .collect();
            (needs.is_empty() || !local.is_empty()).then_some(local)
        });
        fields["needs"] = json!(local_needs);
    }
    fields
}

pub(crate) struct Request<'a> {
    pub root_sha: Option<&'a str>,
    pub include_sha: Option<&'a str>,
    pub content: Option<&'a str>,
    pub project_path: &'a str,
    pub project_url: Url,
    pub dry: bool,
    pub jobs: bool,
    pub simulated: Option<Revision<'a>>,
}

pub(crate) async fn validate(app: &App, repo: &Repo, q: Request<'_>) -> WebResult<Value> {
    if q.content.is_some_and(|s| s.trim().is_empty()) {
        return Ok(invalid("Please provide content of .gitlab-ci.yml", q.jobs));
    }
    let doc = match composition::load(
        app,
        composition::IncludeContext {
            actor: &repo.actor,
            pipeline: q
                .simulated
                .as_ref()
                .map(|revision| (revision, PipelineSource::Push)),
            static_lint: !q.dry,
            db: None,
            overrides: None,
            root_inputs: None,
        },
        repo,
        q.root_sha,
        q.include_sha,
        q.content,
        composition::ROOT,
    )
    .await
    {
        Ok(Some(doc)) => doc,
        Ok(None) => return Ok(invalid("Please provide content of .gitlab-ci.yml", q.jobs)),
        Err(e) if e.is::<composition::ReadError>() => return Err(internal(e)),
        Err(e) => {
            let message = submitted_yaml_error(q.content, &e).unwrap_or_else(|| format!("{e:#}"));
            return Ok(invalid(&message, q.jobs));
        }
    };
    let mut display = doc.map.clone();
    if let Err(e) = composition::expand(&mut display, true) {
        return Ok(invalid(&e.to_string(), q.jobs));
    }
    let merged = format!(
        "---\n{}",
        yaml_serde::to_string(&display).map_err(internal)?
    );
    let mut includes = Vec::new();
    for file in doc.included {
        let source = file.location.external.as_ref();
        let (context, anonymous) = match &file.project {
            Some(declaration) => (
                declaration.display_parent.as_deref(),
                declaration.display_anonymous,
            ),
            None => (source, file.location.anonymous),
        };
        let (project, context_sha) = context.map_or_else(
            || {
                if anonymous {
                    (None, None)
                } else {
                    (Some(q.project_path), q.include_sha)
                }
            },
            |parent| (Some(parent.project.as_str()), Some(parent.sha.as_str())),
        );
        if file.location.remote.is_some() {
            includes.push(json!({"type":"remote","location":file.location.path,"blob":null,
                "raw":file.location.path,"extra":{},"context_project":project,"context_sha":context_sha}));
            continue;
        }
        if file.location.template {
            let raw = format!("{}{}", super::templates::RAW_URL, file.location.path);
            includes.push(
                json!({"type":"template","location":file.location.path,"blob":null,"raw":raw,
                "extra":{},"context_project":project,"context_sha":context_sha}),
            );
            continue;
        }
        let (url, sha) = if let Some(source) = source {
            (&source.url, source.sha.as_str())
        } else {
            (
                &q.project_url,
                q.include_sha
                    .ok_or_else(|| internal("missing include revision"))?,
            )
        };
        let (kind, extra) = if let Some(declaration) = &file.project {
            let target = source.ok_or_else(|| internal("missing project include origin"))?;
            (
                "file",
                json!({"project":target.project,"ref":declaration.reference}),
            )
        } else {
            ("local", json!({}))
        };
        let link = |action: &str| -> WebResult<Url> {
            let mut url = url.clone();
            url.path_segments_mut()
                .map_err(|_| internal("invalid project URL"))?
                .extend(["-", action, sha])
                .extend(file.location.path.split('/'));
            Ok(url)
        };
        if let Some(component) = file.project.as_ref().and_then(|p| p.component.as_ref()) {
            includes.push(
                json!({"type":"component","location":component.address,"blob":link("blob")?.as_str(),
                "raw":null,"extra":{},"context_project":project,"context_sha":context_sha}),
            );
            continue;
        }
        includes.push(json!({"type":kind,"location":file.location.path,"blob":link("blob")?.as_str(),"raw":link("raw")?.as_str(),
            "extra":extra,"context_project":project,"context_sha":context_sha}));
    }
    let mut body =
        json!({"valid":true,"errors":[],"warnings":[],"merged_yaml":merged,"includes":includes});
    let overrides = BTreeMap::new();
    let environment = match q
        .simulated
        .as_ref()
        .filter(|_| config::needs_context(&doc.map))
    {
        Some(revision) => {
            let mut db = app.db.acquire().await.map_err(internal)?;
            Some(
                rule_environment(
                    repo,
                    &doc.map,
                    &mut RuleContext {
                        app,
                        db: &mut db,
                        revision,
                        source: PipelineSource::Push,
                        overrides: &overrides,
                        inputs: None,
                    },
                )
                .await
                .map_err(internal)?,
            )
        }
        None => None,
    };
    let cache_ref = q.simulated.as_ref().map(|revision| (repo, revision.sha));
    match config::compile(
        doc.map,
        environment.as_ref(),
        None,
        doc.includes_filtered,
        cache_ref,
    )
    .await
    {
        Ok(config) if config.rejected.is_some() => {
            let message = config.rejected.unwrap().message();
            body["valid"] = json!(false);
            body["errors"] = json!([message]);
            if q.jobs {
                body["jobs"] = Value::Array(
                    config
                        .jobs
                        .iter()
                        .map(|job| describe_job(job, q.dry))
                        .collect(),
                );
            }
        }
        Ok(config) if q.jobs => {
            let mut jobs = config.jobs;
            jobs.sort_by_key(|j| j.index);
            body["jobs"] = Value::Array(jobs.iter().map(|j| describe_job(j, q.dry)).collect());
        }
        Ok(_) => {}
        Err(e) if e.is::<composition::ReadError>() => return Err(internal(e)),
        Err(e) => {
            body["valid"] = json!(false);
            body["errors"] = if let Some(delayed) = e.downcast_ref::<super::delayed::Invalid>() {
                json!(delayed.0)
            } else {
                let message =
                    submitted_job_regexp_error(q.content, &e).unwrap_or_else(|| format!("{e:#}"));
                json!([message])
            };
            if q.jobs {
                body["jobs"] = json!([]);
            }
        }
    }
    Ok(body)
}
