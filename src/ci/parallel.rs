use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::{collections::BTreeMap, sync::LazyLock};
use yaml_serde::{Mapping, Value};

const MAX_VARIANTS: usize = 200;
const MAX_EXPANDED_BYTES: usize = 32 * 1024 * 1024;

pub(super) struct Node {
    pub index: i32,
    pub total: i32,
}

struct Variant {
    name: String,
    variables: Mapping,
}

pub(crate) fn group_name(name: &str) -> &str {
    static SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:[\x08\s:]+(?:\[.*\]|\d+[\s:/\\]+\d+)){1,3}\s*\z").unwrap()
    });
    SUFFIX
        .find(name)
        .map_or(name, |suffix| &name[..suffix.start()])
        .trim()
}

fn scalar(value: &Value) -> Result<String> {
    match value {
        Value::String(value) => Ok(value.clone()),
        Value::Number(number) if number.is_i64() || number.is_u64() => Ok(number.to_string()),
        _ => anyhow::bail!("matrix values must be strings or integers"),
    }
}

fn interpolate(value: String, variables: Option<&Mapping>) -> Result<String> {
    static EXPRESSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\$\[\[\s*matrix\.([a-zA-Z0-9_-]+)\s*\]\]").unwrap());
    let Some(variables) = variables else {
        return Ok(value);
    };
    let mut expanded = String::new();
    let mut position = 0;
    for fields in EXPRESSION.captures_iter(&value) {
        let Some(matched) = fields.get(0) else {
            continue;
        };
        let variable = &fields[1];
        let replacement = variables
            .get(variable)
            .and_then(Value::as_str)
            .with_context(|| format!("'{variable}' does not exist in matrix configuration"))?;
        expanded.push_str(&value[position..matched.start()]);
        expanded.push_str(replacement);
        position = matched.end();
        ensure!(expanded.len() <= 10_000, "matrix value is too long");
    }
    expanded.push_str(&value[position..]);
    Ok(expanded)
}

fn matrix(name: &str, parallel: Value, variables: Option<&Mapping>) -> Result<Vec<Variant>> {
    let definition = parallel
        .as_mapping()
        .context("parallel must be an integer or a matrix")?;
    ensure!(
        definition.len() == 1,
        "parallel:matrix must be the only key"
    );
    let rows = definition
        .get("matrix")
        .and_then(Value::as_sequence)
        .context("parallel:matrix must be a list of variable mappings")?;
    let mut variants = Vec::new();
    for row in rows {
        let row = row
            .as_mapping()
            .context("each matrix row must be a variable mapping")?;
        ensure!(
            !row.is_empty() && row.len() <= 256,
            "invalid matrix row size"
        );
        let mut combinations = vec![Mapping::new()];
        let mut name_length = name.chars().count() + 2;
        for (key, values) in row {
            let key = scalar(key)?;
            ensure!(
                super::valid_variable_key(&key),
                "invalid matrix variable name"
            );
            let values = values
                .as_sequence()
                .map_or_else(|| std::slice::from_ref(values), Vec::as_slice);
            ensure!(
                combinations.len().saturating_mul(values.len()) <= MAX_VARIANTS - variants.len(),
                "parallel matrix generates more than {MAX_VARIANTS} jobs"
            );
            let values = values
                .iter()
                .map(|value| {
                    let value = interpolate(scalar(value)?, variables)?;
                    ensure!(
                        value.chars().count() <= 255 && !value.contains('\0'),
                        "invalid matrix value"
                    );
                    Ok(value)
                })
                .collect::<Result<Vec<_>>>()?;
            name_length += values
                .iter()
                .map(|value| value.chars().count())
                .max()
                .unwrap_or(0)
                + 2;
            ensure!(
                name_length <= 255,
                "parallel matrix job name exceeds 255 characters"
            );
            let key = Value::String(key);
            let mut next = Vec::with_capacity(combinations.len() * values.len());
            for previous in combinations {
                for value in &values {
                    let mut combination = previous.clone();
                    combination.insert(key.clone(), Value::String(value.clone()));
                    next.push(combination);
                }
            }
            combinations = next;
        }
        variants.extend(combinations.into_iter().map(|variables| {
            let values = variables
                .values()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>();
            Variant {
                name: format!("{name}: [{}]", values.join(", ")),
                variables,
            }
        }));
    }
    Ok(variants)
}

fn variants(name: &str, definition: &Mapping, parallel: Value) -> Result<Vec<Variant>> {
    if let Some(total) = parallel.as_i64() {
        ensure!(
            !definition.contains_key("trigger"),
            "trigger jobs cannot use numeric parallel"
        );
        ensure!(
            (1..=MAX_VARIANTS as i64).contains(&total),
            "parallel must be between 1 and {MAX_VARIANTS}"
        );
        return Ok((1..=total)
            .map(|index| Variant {
                name: format!("{name} {index}/{total}"),
                variables: Mapping::new(),
            })
            .collect());
    }
    matrix(name, parallel, None)
}

fn rewrite_needs(
    job: &mut Mapping,
    variables: Option<&Mapping>,
    variants: &BTreeMap<String, Vec<Variant>>,
) -> Result<()> {
    if let Some(Value::Sequence(dependencies)) = job.get_mut("dependencies") {
        *dependencies = std::mem::take(dependencies)
            .into_iter()
            .flat_map(|name| {
                name.as_str()
                    .and_then(|name| variants.get(name))
                    .map_or_else(
                        || vec![name.clone()],
                        |targets| {
                            targets
                                .iter()
                                .map(|target| Value::String(target.name.clone()))
                                .collect()
                        },
                    )
            })
            .collect();
    }
    let Some(raw) = job.get_mut("needs") else {
        return Ok(());
    };
    let entries = match raw {
        Value::Sequence(entries) => std::mem::take(entries),
        Value::Mapping(entry) => vec![Value::Mapping(std::mem::take(entry))],
        _ => return Ok(()),
    };
    let mut needs = Vec::new();
    for mut need in entries {
        let dependency = match &need {
            Value::String(name) => Some(name.as_str()),
            Value::Mapping(fields) if !fields.contains_key("pipeline") => {
                fields.get("job").and_then(Value::as_str)
            }
            _ => None,
        };
        let Some(name) = dependency else {
            needs.push(need);
            continue;
        };
        let name = name.to_owned();
        let selector = need
            .as_mapping_mut()
            .and_then(|fields| fields.remove("parallel"));
        let targets = match (selector, variants.get(&name)) {
            (Some(selector), _) => matrix(&name, selector, variables)?,
            (None, Some(targets)) => {
                needs.extend(
                    targets
                        .iter()
                        .map(|target| renamed_need(&need, &target.name)),
                );
                continue;
            }
            (None, None) => {
                needs.push(need);
                continue;
            }
        };
        needs.extend(
            targets
                .iter()
                .map(|target| renamed_need(&need, &target.name)),
        );
    }
    *raw = Value::Sequence(needs);
    Ok(())
}

fn renamed_need(need: &Value, name: &str) -> Value {
    let name = Value::String(name.into());
    let Some(fields) = need.as_mapping() else {
        return name;
    };
    let mut fields = fields.clone();
    fields.insert(Value::String("job".into()), name);
    Value::Mapping(fields)
}

pub(super) fn expand(
    mut root: Mapping,
    maximum_jobs: usize,
) -> Result<(Mapping, BTreeMap<String, Node>)> {
    let mut parallel_jobs = BTreeMap::new();
    let mut expanded_count = root.len();
    let mut expanded_bytes = 0usize;
    for (key, value) in &mut root {
        let Some(definition) = value.as_mapping_mut() else {
            continue;
        };
        let Some(parallel) = definition.remove("parallel") else {
            continue;
        };
        let name = key.as_str().context("job name must be a string")?;
        let variants = variants(name, definition, parallel)
            .with_context(|| format!("invalid parallel for job {name}"))?;
        expanded_count = expanded_count - 1 + variants.len();
        ensure!(expanded_count <= maximum_jobs, "too many CI jobs");
        let mut remaining = MAX_EXPANDED_BYTES;
        super::inputs::measure(value, &mut remaining, 0).context("parallel job is too large")?;
        expanded_bytes += (MAX_EXPANDED_BYTES - remaining) * variants.len();
        ensure!(
            expanded_bytes <= MAX_EXPANDED_BYTES,
            "expanded parallel job configuration is too large"
        );
        parallel_jobs.insert(name.to_owned(), variants);
    }
    if parallel_jobs.is_empty() {
        return Ok((root, BTreeMap::new()));
    }

    let mut expanded = Mapping::new();
    let mut nodes = BTreeMap::new();
    for (key, mut value) in root {
        let Some(definition) = value.as_mapping_mut() else {
            expanded.insert(key, value);
            continue;
        };
        let Some(variants) = key.as_str().and_then(|name| parallel_jobs.get(name)) else {
            rewrite_needs(definition, None, &parallel_jobs)?;
            if let Some(name) = key.as_str() {
                nodes.remove(name);
            }
            expanded.insert(key, value);
            continue;
        };
        for (index, variant) in variants.iter().enumerate() {
            let mut job = definition.clone();
            if !variant.variables.is_empty() {
                let key = Value::String("variables".into());
                let mut variables = match job.remove(&key) {
                    None | Some(Value::Null) => Mapping::new(),
                    Some(Value::Mapping(variables)) => variables,
                    _ => anyhow::bail!("job variables must be a mapping"),
                };
                variables.extend(variant.variables.clone());
                job.insert(key, Value::Mapping(variables));
            }
            rewrite_needs(&mut job, Some(&variant.variables), &parallel_jobs)?;
            nodes.insert(
                variant.name.clone(),
                Node {
                    index: index as i32 + 1,
                    total: variants.len() as i32,
                },
            );
            expanded.insert(Value::String(variant.name.clone()), Value::Mapping(job));
        }
    }
    Ok((expanded, nodes))
}
