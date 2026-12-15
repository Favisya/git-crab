use super::{composition, rule_expression};
use crate::{App, repository::Repo};
use anyhow::{Context, Result, bail, ensure};
use regex::{
    Regex,
    bytes::{Regex as ByteRegex, RegexBuilder as InputRegexBuilder},
};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    sync::LazyLock,
};
use yaml_serde::{Mapping, Value};

pub(super) const MAX_INPUTS: usize = 128;
const MAX_INPUT_ERRORS: usize = 3;
const MAX_EXPANDED_BYTES: usize = 2 * 1024 * 1024;
const MAX_BLOCKS: usize = 10_000;
const MAX_DEPTH: usize = 64;

#[derive(Clone, Default)]
pub(super) struct Budget {
    bytes: usize,
    blocks: usize,
}

impl Budget {
    fn charge(&mut self, weight: usize) -> Result<()> {
        self.blocks += 1;
        ensure!(
            self.blocks <= MAX_BLOCKS,
            "interpolated CI configuration is too large"
        );
        self.grow(weight)
    }

    fn grow(&mut self, weight: usize) -> Result<()> {
        self.bytes += weight;
        ensure!(
            self.bytes <= MAX_EXPANDED_BYTES,
            "interpolated CI configuration is too large"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    #[default]
    String,
    Boolean,
    Number,
    Array,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Spec {
    #[serde(rename = "type")]
    pub kind: Kind,
    pub options: Option<Vec<Value>>,
    pub regex: Option<String>,
    pub rules: Option<Vec<Rule>>,
    pub description: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rule {
    #[serde(rename = "if")]
    pub condition: Option<String>,
    pub options: Option<Vec<Value>>,
    pub default: Value,
}

pub(crate) struct Definition {
    pub name: String,
    pub spec: Spec,
    pub default: Option<Value>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Header {
    inputs: Option<Mapping>,
    component: Option<Vec<String>>,
    #[serde(rename = "description")]
    _description: Option<String>,
}

struct Input {
    value: Value,
    weight: usize,
}

pub(super) struct Component<'a> {
    pub address: &'a str,
    pub name: &'a str,
    pub sha: &'a str,
    pub reference: &'a str,
    pub version: Option<&'a str>,
}

#[derive(Default)]
struct Interpolation<'a> {
    inputs: BTreeMap<String, Input>,
    component: BTreeMap<String, Input>,
    variables: Option<&'a BTreeMap<String, ExpansionVariable>>,
}

impl Interpolation<'_> {
    fn field(&self, expression: &str) -> Result<&Input> {
        let (context, key) = expression
            .split_once('.')
            .filter(|(_, key)| valid_name(key))
            .context("unsupported CI input interpolation expression")?;
        let fields = match context {
            "inputs" => &self.inputs,
            "component" => &self.component,
            _ => bail!("unknown interpolation provided: `{context}` in `{expression}`"),
        };
        fields
            .get(key)
            .with_context(|| format!("unknown interpolation provided: `{key}` in `{expression}`"))
    }
}

pub(crate) enum ExpansionVariable {
    Plain(String),
    Masked,
}

#[derive(Debug)]
pub(super) struct VariablesNeeded;

impl std::fmt::Display for VariablesNeeded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CI input expansion requires configuration variables")
    }
}

impl std::error::Error for VariablesNeeded {}

#[derive(Debug)]
pub(super) struct ExternalInputsNeeded(pub(super) Value);

impl std::fmt::Display for ExternalInputsNeeded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("invalid or unsupported CI spec header")
    }
}

impl std::error::Error for ExternalInputsNeeded {}

#[derive(Debug)]
pub(super) struct DuplicateInputs(String);

impl std::fmt::Display for DuplicateInputs {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for DuplicateInputs {}

#[derive(Debug)]
pub(super) struct InputErrors(String);

impl std::fmt::Display for InputErrors {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for InputErrors {}

pub(super) fn parse(
    source: &[u8],
    arguments: Option<&Mapping>,
    budget: &mut Budget,
    variables: Option<&BTreeMap<String, ExpansionVariable>>,
    component: Option<&Component<'_>>,
    external: Option<&[Mapping]>,
    literal_arguments: bool,
) -> Result<Mapping> {
    let (header, content) = documents(source)?;
    let Some(header) = header else {
        ensure!(
            arguments.is_none_or(Mapping::is_empty),
            "Given inputs not defined in the `spec` section of the included configuration file"
        );
        return Ok(content);
    };
    if let Some(component) = component {
        ensure!(
            !header
                .as_mapping()
                .is_some_and(|header| header.contains_key("include")),
            "Component `{}` cannot use `spec:include`. This keyword is not supported in components",
            component.address
        );
    }
    let (header, includes) = decode_header(header)?;
    let inline = header.inputs.unwrap_or_default();
    let specifications = match (includes, external) {
        (None, _) => inline,
        (Some(_), Some(files)) => merge_specifications(files, inline)?,
        (Some(includes), None) => return Err(ExternalInputsNeeded(includes).into()),
    };
    let fields = Interpolation {
        inputs: resolve(specifications, arguments, literal_arguments)?,
        component: component_fields(header.component.unwrap_or_default(), component)?,
        variables,
    };
    match interpolate(Value::Mapping(content), &fields, budget, 0)? {
        Value::Mapping(content) => Ok(content),
        _ => unreachable!("interpolation preserves the root mapping"),
    }
}

fn merge_specifications(files: &[Mapping], inline: Mapping) -> Result<Mapping> {
    let mut combined = Mapping::new();
    let mut duplicates = HashSet::new();
    for (name, specification) in files.iter().flatten().chain(&inline) {
        if combined
            .insert(name.clone(), specification.clone())
            .is_some()
        {
            duplicates.insert(name);
        }
    }
    if !duplicates.is_empty() {
        let names = combined
            .keys()
            .filter(|name| duplicates.contains(*name))
            .map(|name| name.as_str().unwrap_or("(invalid input name)"))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(DuplicateInputs(format!(
            "Duplicate input keys found: {names}. Input keys must be unique across all included files and inline specifications."
        )).into());
    }
    Ok(combined)
}

fn documents(source: &[u8]) -> Result<(Option<Value>, Mapping)> {
    let mut yaml = yaml_serde::Deserializer::from_slice(source);
    let mut first = Mapping::deserialize(yaml.next().context("empty CI configuration")?)
        .context("expected a CI YAML mapping")?;
    let Some(content) = yaml.next() else {
        return Ok((None, first));
    };
    let header = first.remove("spec").context("expected a CI spec header")?;
    ensure!(first.is_empty(), "unexpected key in the CI spec header");
    let content = Mapping::deserialize(content).context("expected a CI YAML mapping after spec")?;
    ensure!(yaml.next().is_none(), "too many CI YAML documents");
    Ok((Some(header), content))
}

fn decode_header(mut header: Value) -> Result<(Header, Option<Value>)> {
    let includes = header
        .as_mapping_mut()
        .and_then(|header| header.remove("include"));
    let header = yaml_serde::from_value(header).context("invalid or unsupported CI spec header")?;
    Ok((header, includes))
}

pub(crate) async fn definitions(app: &App, repo: &Repo, sha: &str) -> Result<Vec<Definition>> {
    let mut total = 0;
    let Some(source) = composition::document(repo, sha, composition::ROOT, &mut total).await?
    else {
        return Ok(Vec::new());
    };
    let (header, _) = documents(&source)?;
    let Some(header) = header else {
        return Ok(Vec::new());
    };
    let (header, includes) = decode_header(header)?;
    let inline = header.inputs.unwrap_or_default();
    let inputs = if let Some(includes) = includes {
        let files = composition::root_header_inputs(app, repo, sha, includes, total).await?;
        merge_specifications(&files, inline)?
    } else {
        inline
    };
    ensure!(inputs.len() <= MAX_INPUTS, "too many CI inputs");
    inputs
        .into_iter()
        .map(|(key, value)| definition(key, value))
        .collect()
}

pub(super) fn definition(key: Value, value: Value) -> Result<Definition> {
    let Value::String(name) = key else {
        bail!("invalid CI input name");
    };
    ensure!(valid_name(&name), "invalid CI input name");
    let mut fields = match value {
        Value::Null => Mapping::new(),
        Value::Mapping(fields) => fields,
        _ => bail!("invalid specification for `{name}` input"),
    };
    ensure!(
        fields
            .get("regex")
            .is_none_or(|pattern| pattern.is_null() || pattern.is_string()),
        "header:spec:inputs:{name} input regex should be a string"
    );
    let default = fields.remove("default");
    if fields.contains_key("rules") {
        ensure!(
            default.is_none() && !fields.contains_key("options"),
            "`{name}` input: rules cannot be combined with options or default"
        );
    }
    let spec = yaml_serde::from_value(Value::Mapping(fields))
        .with_context(|| format!("invalid or unsupported specification for `{name}` input"))?;
    Ok(Definition {
        name,
        spec,
        default,
    })
}

fn component_fields(
    names: Vec<String>,
    component: Option<&Component<'_>>,
) -> Result<BTreeMap<String, Input>> {
    let mut fields = BTreeMap::new();
    for name in names {
        let value = match name.as_str() {
            "name" => component.map(|component| component.name),
            "sha" => component.map(|component| component.sha),
            "reference" => component.map(|component| component.reference),
            "version" => component.and_then(|component| component.version),
            _ => bail!("spec:component contains an unsupported key: `{name}`"),
        };
        if component.is_some() {
            fields.insert(
                name,
                Input {
                    weight: 32 + value.map_or(0, str::len),
                    value: value.map_or(Value::Null, |value| Value::String(value.to_owned())),
                },
            );
        }
    }
    Ok(fields)
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn resolve(
    specs: Mapping,
    arguments: Option<&Mapping>,
    literal_arguments: bool,
) -> Result<BTreeMap<String, Input>> {
    let empty = Mapping::new();
    let arguments = arguments.unwrap_or(&empty);
    ensure!(
        specs.len() <= MAX_INPUTS && arguments.len() <= MAX_INPUTS,
        "too many CI inputs"
    );
    let mut unknown = Vec::new();
    for key in arguments.keys() {
        let name = key
            .as_str()
            .filter(|name| valid_name(name))
            .context("invalid CI input name")?;
        if !specs.contains_key(name) {
            unknown.push(name);
        }
    }
    let definitions = specs
        .into_iter()
        .map(|(key, value)| definition(key, value))
        .collect::<Result<Vec<_>>>()?;
    let mut errors = Vec::new();
    if !unknown.is_empty() {
        errors.push(format!("unknown input arguments: {}", unknown.join(", ")));
    }
    let mut resolved = BTreeMap::new();
    for definition in definitions {
        match resolve_input(
            definition,
            arguments,
            &resolved,
            &mut errors,
            literal_arguments,
        ) {
            Ok((name, input)) => {
                resolved.insert(name, input);
            }
            Err(error) => errors.push(format!("{error:#}")),
        }
        // GitLab joins the first three messages into one diagnostic for an include.
        if errors.len() >= MAX_INPUT_ERRORS {
            errors.truncate(MAX_INPUT_ERRORS);
            break;
        }
    }
    if !errors.is_empty() {
        return Err(InputErrors(errors.join(", ")).into());
    }
    Ok(resolved)
}

fn resolve_input(
    Definition {
        name,
        mut spec,
        mut default,
    }: Definition,
    arguments: &Mapping,
    resolved: &BTreeMap<String, Input>,
    errors: &mut Vec<String>,
    literal_arguments: bool,
) -> Result<(String, Input)> {
    if let Some(options) = &spec.options {
        ensure!(
            !matches!(spec.kind, Kind::Boolean) && (1..=50).contains(&options.len()),
            "`{name}` input: invalid options"
        );
    }
    let conditional = spec.rules.is_some();
    if let Some(rules) = spec.rules.take() {
        // GitLab exposes supplied values and already resolved inputs to each declaration.
        let mut values: BTreeMap<&str, &Value> = arguments
            .iter()
            .filter_map(|(key, value)| key.as_str().map(|name| (name, value)))
            .collect();
        values.extend(
            resolved
                .iter()
                .map(|(name, input)| (name.as_str(), &input.value)),
        );
        if !rules.is_empty() {
            default = Some(Value::Null);
        }
        if let Some(rule) = matching_rule(rules, &values, &name)? {
            default = Some(rule.default);
            if !matches!(spec.kind, Kind::Boolean) {
                spec.options = rule.options;
            }
        }
    }
    let mut regex = None;
    let default = default
        .map(|value| {
            if value.is_null() {
                Ok(if matches!(spec.kind, Kind::String) {
                    Value::String(String::new())
                } else {
                    value
                })
            } else {
                checked(
                    value,
                    &name,
                    &spec,
                    &mut regex,
                    "default",
                    conditional.then_some(&mut *errors),
                    false,
                )
            }
        })
        .transpose()?;
    let provided = arguments
        .get(&name)
        .filter(|value| !(value.is_null() || conditional && value.as_str() == Some("")));
    let value = if let Some(value) = provided {
        let show_literal =
            literal_arguments && matches!(spec.kind, Kind::String) && safe_literal(value);
        checked(
            value.clone(),
            &name,
            &spec,
            &mut regex,
            "provided",
            conditional.then_some(errors),
            show_literal,
        )?
    } else {
        default.with_context(|| format!("`{name}` input: required value has not been provided"))?
    };
    let mut remaining = MAX_EXPANDED_BYTES;
    measure(&value, &mut remaining, 0)?;
    Ok((
        name,
        Input {
            value,
            weight: MAX_EXPANDED_BYTES - remaining,
        },
    ))
}

fn matching_rule(
    rules: Vec<Rule>,
    values: &BTreeMap<&str, &Value>,
    name: &str,
) -> Result<Option<Rule>> {
    let mut selected = None;
    for rule in rules {
        if let Some(options) = &rule.options {
            ensure!(options.len() <= 50, "`{name}` input: too many rule options");
            let defaults = rule
                .default
                .as_sequence()
                .map_or_else(|| std::slice::from_ref(&rule.default), Vec::as_slice);
            ensure!(
                options.is_empty() || defaults.iter().all(|value| options.contains(value)),
                "`{name}` input: rule default must be one of the options"
            );
        }
        let matched = rule
            .condition
            .as_deref()
            .map(|condition| rule_expression::evaluate_inputs(condition, values))
            .transpose()
            .with_context(|| format!("`{name}` input: invalid rule expression"))?
            .unwrap_or(true);
        if matched && selected.is_none() {
            selected = Some(rule);
        }
    }
    Ok(selected)
}

struct InputRegex {
    regex: ByteRegex,
    unclosed_quote: bool,
}

impl InputRegex {
    fn is_match(&self, value: &str) -> bool {
        // GitLab's scan adds a capture to a pattern without groups. An open quote
        // consumes that group's closing parenthesis and the scan never matches.
        (!self.unclosed_quote || self.regex.captures_len() > 1)
            && self.regex.is_match(value.as_bytes())
    }
}

pub(super) fn validate_job_value(
    value: Value,
    name: &str,
    spec: &Spec,
    origin: &str,
) -> Result<Value> {
    let show_literal = origin == "provided" && safe_literal(&value);
    checked(value, name, spec, &mut None, origin, None, show_literal)
}

fn safe_literal(value: &Value) -> bool {
    value.as_str().is_some_and(|literal| {
        !literal.is_empty()
            && literal.len() <= 128
            && literal
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    })
}

fn checked(
    value: Value,
    name: &str,
    spec: &Spec,
    regex: &mut Option<InputRegex>,
    origin: &str,
    mut diagnostics: Option<&mut Vec<String>>,
    show_literal: bool,
) -> Result<Value> {
    let conditional = diagnostics.is_some();
    let mut reject = |message| {
        if let Some(errors) = diagnostics.as_deref_mut() {
            errors.push(message);
            Ok(())
        } else {
            Err(anyhow::Error::msg(message))
        }
    };
    let value = match spec.kind {
        Kind::String => match value {
            Value::String(_) => value,
            _ => Value::String(scalar(&value)?.into_owned()),
        },
        _ => match &value {
            Value::String(text) => serde_json::from_str::<Value>(text).unwrap_or(value),
            _ => value,
        },
    };
    let wrong_type = match spec.kind {
        Kind::Boolean if !value.is_bool() => Some("a boolean"),
        Kind::Number if !value.as_f64().is_some_and(f64::is_finite) => Some("a number"),
        Kind::Array if !value.is_sequence() => Some("an array"),
        _ => None,
    };
    if let Some(expected) = wrong_type {
        reject(format!("`{name}` input: {origin} value is not {expected}"))?;
    }
    if let Some(options) = &spec.options {
        let invalid = match spec.kind {
            Kind::String => !options
                .iter()
                .any(|option| scalar(option).ok().as_deref() == value.as_str()),
            Kind::Array => value
                .as_sequence()
                .is_some_and(|values| values.iter().any(|entry| !options.contains(entry))),
            _ => !options.contains(&value),
        };
        if invalid {
            let detail = (conditional || show_literal)
                .then(|| option_rejection(&value, options, &spec.kind))
                .flatten()
                .unwrap_or_else(|| format!("{origin} value is not in the list of allowed options"));
            reject(format!("`{name}` input: {detail}"))?;
        }
    }
    if let Some(pattern) = spec.regex.as_deref() {
        if !matches!(spec.kind, Kind::String) {
            reject(format!(
                "`{name}` input: RegEx validation can only be used with string inputs"
            ))?;
            return Ok(value);
        }
        let regex = match regex {
            Some(regex) => regex,
            None => regex.insert(
                compile_untrusted_regexp(pattern)
                    .map(|(regex, unclosed_quote)| InputRegex {
                        regex,
                        unclosed_quote,
                    })
                    .with_context(|| format!("`{name}` input: invalid regular expression"))?,
            ),
        };
        if !regex.is_match(value.as_str().unwrap()) {
            reject(format!(
                "`{name}` input: {origin} value does not match required RegEx pattern"
            ))?;
        }
    }
    Ok(value)
}

fn option_rejection(value: &Value, options: &[Value], kind: &Kind) -> Option<String> {
    Some(match kind {
        Kind::Array => {
            let invalid = value
                .as_sequence()?
                .iter()
                .filter(|entry| !options.contains(entry))
                .map(scalar)
                .collect::<Result<Vec<_>>>()
                .ok()?;
            format!(
                "{} cannot be used because it is not in the list of allowed options",
                invalid.join(", ")
            )
        }
        Kind::Number => format!(
            "`{}` cannot be used because it is not in the list of the allowed options",
            scalar(value).ok()?
        ),
        _ => format!(
            "`{}` cannot be used because it is not in the list of allowed options",
            scalar(value).ok()?
        ),
    })
}

pub(crate) fn compile_untrusted_regexp(pattern: &str) -> Option<(ByteRegex, bool)> {
    let (pattern, unclosed_quote) = input_regex_pattern(pattern)?;
    let regex = InputRegexBuilder::new(&pattern)
        .size_limit(256 * 1024)
        .build()
        .ok()?;
    Some((regex, unclosed_quote))
}

pub(crate) fn compile_untrusted_full_regexp(pattern: &str) -> Option<ByteRegex> {
    let (pattern, _) = input_regex_pattern(pattern)?;
    InputRegexBuilder::new(&format!(r"\A(?:{pattern})\z"))
        .size_limit(256 * 1024)
        .build()
        .ok()
}

fn input_regex_pattern(pattern: &str) -> Option<(Cow<'_, str>, bool)> {
    if !pattern.contains(['\\', '[', '(', '{', '*', '+', '?']) {
        return Some((Cow::Borrowed(pattern), false));
    }
    // Normalize the RE2 escapes GitLab uses without changing Unicode mode for named classes.
    let mut chars = pattern.chars();
    let mut translated = String::with_capacity(pattern.len());
    let mut in_class = false;
    let mut class_start = false;
    while let Some(character) = chars.next() {
        match character {
            '[' if !in_class => {
                translated.push('[');
                if chars.as_str().starts_with('^') {
                    chars.next();
                    translated.push('^');
                }
                if let Some(suffix) = literal_hyphen_class(chars.as_str(), &mut translated) {
                    chars = suffix.chars();
                } else {
                    in_class = true;
                    class_start = true;
                }
                continue;
            }
            '[' if chars.as_str().starts_with(':') => {
                let (name, suffix) = chars.as_str().strip_prefix(':')?.split_once(":]")?;
                if !valid_posix_class(name) {
                    return None;
                }
                translated.push_str("[:");
                translated.push_str(name);
                translated.push_str(":]");
                chars = suffix.chars();
            }
            '[' => translated.push_str(r"\["),
            '&' | '~' if in_class => {
                // RE2 treats these as literals, including when written twice.
                translated.push('\\');
                translated.push(character);
            }
            '(' if !in_class => {
                let rest = chars.as_str();
                if let Some(group) = rest.strip_prefix("?P<").or_else(|| rest.strip_prefix("?<")) {
                    let name_len = group
                        .bytes()
                        .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
                        .count();
                    if name_len > 0
                        && let Some(suffix) = group[name_len..].strip_prefix('>')
                    {
                        // Input validation needs the capture count, but never reads capture names.
                        translated.push('(');
                        chars = suffix.chars();
                        continue;
                    }
                }
                if let Some(group) = rest.strip_prefix('?') {
                    let end = group
                        .find(|character: char| {
                            !character.is_ascii_alphabetic() && character != '-'
                        })
                        .unwrap_or(group.len());
                    if matches!(group.as_bytes().get(end), Some(b':' | b')'))
                        && group[..end]
                            .bytes()
                            .any(|flag| !matches!(flag, b'i' | b'm' | b's' | b'U' | b'-'))
                    {
                        return None;
                    }
                }
                translated.push('(');
            }
            '{' if !in_class => {
                let rest = chars.as_str();
                let end = rest
                    .find(|character: char| !character.is_ascii_digit() && character != ',')
                    .unwrap_or(rest.len());
                if rest.as_bytes().get(end) == Some(&b'}')
                    && rest.as_bytes().first().is_some_and(u8::is_ascii_digit)
                {
                    let counts = &rest[..end];
                    let suffix = &rest[end + 1..];
                    if counts
                        .split(',')
                        .filter(|count| !count.is_empty())
                        .any(|count| count.parse::<u32>().map_or(true, |count| count > 1000))
                        || repeated_quantifier(suffix)
                    {
                        return None;
                    }
                }
                translated.push('{');
            }
            '*' | '+' | '?' if !in_class => {
                if repeated_quantifier(chars.as_str()) {
                    return None;
                }
                if chars.as_str().starts_with('?') {
                    chars.next();
                    translated.push(character);
                    translated.push('?');
                    continue;
                }
                translated.push(character);
            }
            '\\' => {
                let escape = chars.next()?;
                let replacement = match escape {
                    'd' | 'D' | 'w' | 'W' | 's' | 'S' => ascii_class_escape(escape)?,
                    'b' | 'B' | 'C' | 'Q' if in_class => return None,
                    'b' => r"(?-u:\b)",
                    'B' => r"(?-u:\B)",
                    'C' => "(?s-u:.)",
                    'Q' => {
                        let Some((literal, suffix)) = chars.as_str().split_once(r"\E") else {
                            translated.push_str(&regex::escape(chars.as_str()));
                            return Some((Cow::Owned(translated), true));
                        };
                        translated.push_str(&regex::escape(literal));
                        chars = suffix.chars();
                        continue;
                    }
                    '0'..='7' => {
                        let extra = chars
                            .as_str()
                            .bytes()
                            .take(2)
                            .take_while(|digit| (b'0'..=b'7').contains(digit))
                            .count();
                        if escape != '0' && extra == 0 {
                            return None;
                        }
                        let mut value = escape.to_digit(8)?;
                        for _ in 0..extra {
                            value = value * 8 + chars.next()?.to_digit(8)?;
                        }
                        translated.push_str(&format!(r"\x{{{value:X}}}"));
                        class_start = false;
                        continue;
                    }
                    'u' | 'U' => return None,
                    'x' | 'p' | 'P' if chars.as_str().starts_with('{') => {
                        let (value, suffix) = chars.as_str()[1..].split_once('}')?;
                        if escape != 'x'
                            && (value.contains(['=', ':'])
                                || value.eq_ignore_ascii_case("ASCII")
                                || value.eq_ignore_ascii_case("Letter"))
                        {
                            // RE2 accepts L and POSIX ascii classes, but not these property aliases.
                            return None;
                        }
                        let (escape, value) = match (escape, value) {
                            // UTF-8 input can contain Unicode scalars, never surrogate code points.
                            ('p', "Cs") | ('P', "^Cs") => ('P', "Any"),
                            ('P', "Cs") | ('p', "^Cs") => ('p', "Any"),
                            ('p' | 'P', value) => match value.strip_prefix('^') {
                                Some(category) if shared_caret_property(category) => {
                                    // RE2 also negates a property with a leading caret.
                                    (if escape == 'p' { 'P' } else { 'p' }, category)
                                }
                                _ => (escape, value),
                            },
                            _ => (escape, value),
                        };
                        translated.push_str(&format!(r"\{escape}{{{value}}}"));
                        chars = suffix.chars();
                        class_start = false;
                        continue;
                    }
                    _ => {
                        translated.push('\\');
                        translated.push(escape);
                        class_start = false;
                        continue;
                    }
                };
                translated.push_str(replacement);
            }
            ']' if in_class && !class_start => {
                in_class = false;
                translated.push(']');
            }
            _ => translated.push(character),
        }
        class_start = false;
    }
    Some((Cow::Owned(translated), false))
}

fn literal_hyphen_class<'a>(rest: &'a str, translated: &mut String) -> Option<&'a str> {
    let (leading_class, rest) = if let Some(escape) = rest.strip_prefix('\\') {
        let kind = escape.chars().next()?;
        let leading_class = ascii_class_escape(kind)?;
        (Some(leading_class), &escape[kind.len_utf8()..])
    } else if let Some(name) = rest.strip_prefix("[:") {
        let (name, suffix) = name.split_once(":]")?;
        if !valid_posix_class(name) {
            return None;
        }
        (Some(&rest[..name.len() + 4]), suffix)
    } else {
        (None, rest)
    };
    let (body, suffix) = rest.split_once(']')?;
    if !body.contains("--")
        || (leading_class.is_some() && !body.starts_with("--"))
        || !body
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !matches!(byte, b'[' | b'\\'))
    {
        return None;
    }

    // RE2 reads a literal followed by '-' and another literal as a range.
    // Escape the endpoints so Rust never interprets '--' as set difference.
    if let Some(leading_class) = leading_class {
        translated.push_str(leading_class);
    }
    let mut remaining = body.as_bytes();
    while let Some((&start, tail)) = remaining.split_first() {
        push_class_literal(char::from(start), translated);
        if let [b'-', end, after @ ..] = tail {
            translated.push('-');
            push_class_literal(char::from(*end), translated);
            remaining = after;
        } else {
            remaining = tail;
        }
    }
    translated.push(']');
    Some(suffix)
}

fn valid_posix_class(name: &str) -> bool {
    matches!(
        name.strip_prefix('^').unwrap_or(name),
        "alnum"
            | "alpha"
            | "ascii"
            | "blank"
            | "cntrl"
            | "digit"
            | "graph"
            | "lower"
            | "print"
            | "punct"
            | "space"
            | "upper"
            | "word"
            | "xdigit"
    )
}

fn ascii_class_escape(escape: char) -> Option<&'static str> {
    Some(match escape {
        'd' => "[0-9]",
        'D' => "[^0-9]",
        'w' => "[0-9A-Za-z_]",
        'W' => "[^0-9A-Za-z_]",
        's' => r"[\t\n\f\r\x20]",
        'S' => r"[^\t\n\f\r\x20]",
        _ => return None,
    })
}

fn push_class_literal(character: char, translated: &mut String) {
    if matches!(character, '-' | '&' | '~' | '^') {
        translated.push('\\');
    }
    translated.push(character);
}

fn repeated_quantifier(suffix: &str) -> bool {
    let tail = suffix.strip_prefix('?').unwrap_or(suffix);
    tail.starts_with(['*', '+', '?'])
}

fn shared_caret_property(name: &str) -> bool {
    // Shared general categories and the canonical extra names verified against RE2.
    matches!(
        name.as_bytes(),
        b"Any"
            | b"Greek"
            | [b'C']
            | [b'C', b'c' | b'f' | b'o']
            | [b'L']
            | [b'L', b'l' | b'm' | b'o' | b't' | b'u']
            | [b'M']
            | [b'M', b'c' | b'e' | b'n']
            | [b'N']
            | [b'N', b'd' | b'l' | b'o']
            | [b'P']
            | [b'P', b'c' | b'd' | b'e' | b'f' | b'i' | b'o' | b's']
            | [b'S']
            | [b'S', b'c' | b'k' | b'm' | b'o']
            | [b'Z']
            | [b'Z', b'l' | b'p' | b's']
    )
}

fn scalar(value: &Value) -> Result<Cow<'_, str>> {
    match value {
        Value::String(text) => Ok(Cow::Borrowed(text)),
        Value::Bool(value) => Ok(Cow::Borrowed(if *value { "true" } else { "false" })),
        Value::Number(number) => Ok(Cow::Owned(number.to_string())),
        Value::Null => Ok(Cow::Borrowed("")),
        _ => bail!("only scalar CI inputs can be embedded in a string"),
    }
}

pub(super) fn measure(value: &Value, remaining: &mut usize, depth: usize) -> Result<()> {
    ensure!(depth <= MAX_DEPTH, "CI input is nested too deeply");
    *remaining = remaining
        .checked_sub(32 + value.as_str().map_or(0, str::len))
        .context("CI input is too large")?;
    match value {
        Value::Sequence(values) => {
            for value in values {
                measure(value, remaining, depth + 1)?;
            }
        }
        Value::Mapping(entries) => {
            for (key, value) in entries {
                measure(key, remaining, depth + 1)?;
                measure(value, remaining, depth + 1)?;
            }
        }
        Value::Tagged(_) => bail!("unsupported YAML tag in CI input"),
        _ => {}
    }
    Ok(())
}

fn interpolate(
    value: Value,
    fields: &Interpolation<'_>,
    budget: &mut Budget,
    depth: usize,
) -> Result<Value> {
    ensure!(depth <= MAX_DEPTH, "CI configuration is nested too deeply");
    match value {
        Value::String(text) => interpolate_text(text, fields, budget),
        Value::Sequence(items) => {
            let mut merged = Vec::new();
            for item in items {
                let was_string = item.is_string();
                match interpolate(item, fields, budget, depth + 1)? {
                    Value::Sequence(values) if was_string => merged.extend(values),
                    other => merged.push(other),
                }
            }
            Ok(Value::Sequence(merged))
        }
        Value::Mapping(entries) => {
            let mut merged = Mapping::new();
            for (key, value) in entries {
                let key = interpolate(key, fields, budget, depth + 1)?;
                let value = interpolate(value, fields, budget, depth + 1)?;
                merged.insert(key, value);
            }
            Ok(Value::Mapping(merged))
        }
        other => Ok(other),
    }
}

fn interpolate_text(
    text: String,
    fields: &Interpolation<'_>,
    budget: &mut Budget,
) -> Result<Value> {
    if !text.contains("$[[") {
        return Ok(Value::String(text));
    }
    let mut merged = String::new();
    let mut rest = text.as_str();
    while let Some((prefix, expression)) = rest.split_once("$[[") {
        let (expression, suffix) = expression
            .split_once("]]")
            .context("unterminated CI input interpolation")?;
        let mut terms = expression.trim_end_matches('|').split('|').map(str::trim);
        let access = terms.next().unwrap_or_default();
        // Matrix expressions are evaluated later, for each expanded job.
        if access.split('.').next() == Some("matrix") {
            merged.push_str(prefix);
            merged.push_str("$[[");
            merged.push_str(expression);
            merged.push_str("]]");
            rest = suffix;
            continue;
        }
        let input = fields.field(access)?;
        budget.charge(input.weight)?;
        let functions: Vec<_> = terms.take(4).collect();
        ensure!(
            functions.len() <= 3,
            "too many functions in interpolation block"
        );
        let mut value = Cow::Borrowed(&input.value);
        for (index, function) in functions.iter().enumerate() {
            value = Cow::Owned(apply_function(
                &value,
                function,
                index + 1 == functions.len(),
                fields,
            )?);
        }
        if !functions.is_empty() {
            let mut remaining = MAX_EXPANDED_BYTES;
            measure(&value, &mut remaining, 0)?;
            budget.grow((MAX_EXPANDED_BYTES - remaining).saturating_sub(input.weight))?;
        }
        if rest.len() == text.len() && prefix.is_empty() && suffix.is_empty() {
            return Ok(value.into_owned());
        }
        merged.push_str(prefix);
        merged.push_str(&scalar(&value)?);
        rest = suffix;
    }
    merged.push_str(rest);
    Ok(Value::String(merged))
}

fn apply_function(
    value: &Value,
    expression: &str,
    last: bool,
    fields: &Interpolation<'_>,
) -> Result<Value> {
    static TRUNCATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\Atruncate\((?-u:\s)*([0-9]+)(?-u:\s)*,(?-u:\s)*([0-9]+)(?-u:\s)*\)?\z")
            .unwrap()
    });
    let string_input = |function| {
        value.as_str().with_context(|| {
            format!("error in `{function}` function: invalid input type: {function} can only be used with string inputs")
        })
    };
    if let Some(argument) = expression
        .strip_prefix("default(")
        .and_then(|value| value.strip_suffix(')'))
    {
        let fallback = match argument
            .strip_prefix('\'')
            .and_then(|value| value.strip_suffix('\''))
            .filter(|value| !value.contains('\''))
        {
            Some(literal) => Value::String(literal.to_owned()),
            None => fields
                .field(argument)
                .map(|input| input.value.clone())
                .map_err(|error| {
                    anyhow::anyhow!("error in `default` function: invalid argument: {error}")
                })?,
        };
        return Ok(if value.is_null() || value.as_str() == Some("") {
            fallback
        } else {
            value.clone()
        });
    }
    if let Some(arguments) = TRUNCATE.captures(expression) {
        let limit = |index: usize| arguments[index].parse::<usize>().unwrap_or(usize::MAX);
        let input = string_input("truncate")?;
        return Ok(Value::String(
            input.chars().skip(limit(1)).take(limit(2)).collect(),
        ));
    }
    if let Some(separator) = expression
        .strip_prefix("split('")
        .and_then(|rest| rest.strip_suffix("')"))
        .filter(|separator| !separator.contains('\''))
    {
        ensure!(
            last,
            "split() must be the last function in a chain (it returns an array, not a string)"
        );
        let input = string_input("split")?;
        ensure!(
            !separator.is_empty(),
            "error in `split` function: invalid argument: separator cannot be empty"
        );
        return Ok(Value::Sequence(if separator == " " {
            split_values(input.split(ruby_space))?
        } else {
            split_values(input.split(separator))?
        }));
    }
    if expression == "posix_escape" {
        return Ok(Value::String(escape_shell_word(string_input(
            "posix_escape",
        )?)?));
    }
    if expression == "expand_vars" {
        return Ok(Value::String(expand_existing(
            string_input("expand_vars")?,
            fields.variables,
        )?));
    }
    bail!(
        "no function matching `{expression}`: check that the function name, arguments, and types are correct"
    )
}

fn expand_existing(
    input: &str,
    variables: Option<&BTreeMap<String, ExpansionVariable>>,
) -> Result<String> {
    static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"\$([A-Za-z_][A-Za-z0-9_]*)|\$\{([A-Za-z_][A-Za-z0-9_]*)\}|%([A-Za-z_][A-Za-z0-9_]*)%",
        )
        .unwrap()
    });
    let mut matches = REFERENCE.captures_iter(input).peekable();
    if matches.peek().is_none() {
        return Ok(input.to_owned());
    }
    let variables = variables.ok_or(VariablesNeeded)?;
    let mut expanded = String::with_capacity(input.len());
    let mut offset = 0;
    for capture in matches {
        let reference = capture.get(0).unwrap();
        let name = capture
            .get(1)
            .or_else(|| capture.get(2))
            .or_else(|| capture.get(3))
            .unwrap()
            .as_str();
        let replacement = match variables.get(name) {
            Some(ExpansionVariable::Plain(value)) => value.as_str(),
            Some(ExpansionVariable::Masked) => {
                bail!(
                    "error in `expand_vars` function: variable expansion error: masked variables cannot be expanded"
                );
            }
            None => reference.as_str(),
        };
        expanded.push_str(&input[offset..reference.start()]);
        ensure!(
            expanded.len() + replacement.len() <= MAX_EXPANDED_BYTES,
            "CI input is too large"
        );
        expanded.push_str(replacement);
        offset = reference.end();
    }
    expanded.push_str(&input[offset..]);
    Ok(expanded)
}

fn ruby_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

fn split_values<'a>(parts: impl Iterator<Item = &'a str>) -> Result<Vec<Value>> {
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut values = Vec::new();
    for part in parts {
        let part = part.trim_matches(|character| character == '\0' || ruby_space(character));
        if !part.is_empty() {
            remaining = remaining
                .checked_sub(32 + part.len())
                .context("CI input is too large")?;
            values.push(Value::String(part.to_owned()));
        }
    }
    Ok(values)
}

fn escape_shell_word(input: &str) -> Result<String> {
    if input.is_empty() {
        return Ok("''".to_owned());
    }
    let mut escaped = String::with_capacity(input.len());
    for character in input.chars() {
        if character == '\n' {
            escaped.push_str("'\n'");
        } else {
            if !character.is_ascii_alphanumeric()
                && !matches!(character, '_' | '-' | '.' | ',' | ':' | '+' | '/' | '@')
            {
                escaped.push('\\');
            }
            escaped.push(character);
        }
        ensure!(escaped.len() <= MAX_EXPANDED_BYTES, "CI input is too large");
    }
    Ok(escaped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_diagnostics_group_unknown_names_and_limit_errors_in_declaration_order() {
        let source = b"spec:\n  inputs:\n    required:\n    enabled: {type: boolean}\n    count: {type: number}\n---\njob: {script: echo ok}\n";
        let arguments = yaml_serde::from_str("z_extra: z\na_extra: a\nenabled: invalid\n").unwrap();
        let error = parse(
            source,
            Some(&arguments),
            &mut Budget::default(),
            None,
            None,
            None,
            false,
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "unknown input arguments: z_extra, a_extra, `required` input: required value has not been provided, `enabled` input: provided value is not a boolean"
        );
    }

    #[test]
    fn conditional_input_diagnostics_keep_validation_order_and_cap() {
        let template = |kind, regex, options, default_value| {
            format!(
                "spec:
  inputs:
    target: {{default: prod}}
    size:
      type: {kind}
{regex}      rules:
        - if: $[[ inputs.target ]] == 'prod'
          options: {options}
          default: {default_value}
        - default: null
    threads: {{type: number, default: 2}}
    enabled: {{type: boolean, default: false}}
---
job: {{script: echo ok}}"
            )
        };
        let number = template("number", "", "[2, 3]", "2");
        let string = template("string", "", "[medium, large]", "medium");
        let regex = template(
            "string",
            "      regex: '^large$'\n",
            "[medium, large]",
            "medium",
        );
        let array = template("array", "", "[1, 2]", "[1]");
        for (source, arguments, expected) in [
            (
                &string,
                "size: tiny",
                "`size` input: `tiny` cannot be used because it is not in the list of allowed options",
            ),
            (
                &number,
                "size: 9",
                "`size` input: `9` cannot be used because it is not in the list of the allowed options",
            ),
            (
                &number,
                "size: tiny\nthreads: tiny\nenabled: 'yes'",
                "`size` input: provided value is not a number, `size` input: `tiny` cannot be used because it is not in the list of the allowed options, `threads` input: provided value is not a number",
            ),
            (
                &number,
                "unknown_b: 5\nunknown_a: 7\nsize: tiny\nthreads: tiny",
                "unknown input arguments: unknown_b, unknown_a, `size` input: provided value is not a number, `size` input: `tiny` cannot be used because it is not in the list of the allowed options",
            ),
            (
                &array,
                "size: [9, 8, 9]",
                "`size` input: 9, 8, 9 cannot be used because it is not in the list of allowed options",
            ),
            (
                &array,
                "size: tiny",
                "`size` input: provided value is not an array",
            ),
            (
                &regex,
                "size: tiny",
                "`size` input: default value does not match required RegEx pattern, `size` input: `tiny` cannot be used because it is not in the list of allowed options, `size` input: provided value does not match required RegEx pattern",
            ),
        ] {
            let arguments = yaml_serde::from_str(arguments).unwrap();
            let error = parse(
                source.as_bytes(),
                Some(&arguments),
                &mut Budget::default(),
                None,
                None,
                None,
                false,
            )
            .unwrap_err();
            assert!(error.is::<InputErrors>());
            assert_eq!(error.to_string(), expected);
        }
    }

    #[test]
    fn conditional_inputs_compare_integers_and_floats_without_rounding() {
        for (left, right, right_kind, expected) in [
            ("1", "1.0", "number", "same"),
            ("-1", "-1.0", "number", "same"),
            ("1", "1.5", "number", "different"),
            (
                "9007199254740993",
                "9007199254740992.0",
                "number",
                "different",
            ),
            (
                "18446744073709551615",
                "18446744073709551616.0",
                "number",
                "different",
            ),
            ("1", "'1'", "string", "different"),
        ] {
            let source = format!(
                "spec:
  inputs:
    left: {{type: number, default: {left}}}
    right: {{type: {right_kind}, default: {right}}}
    result:
      rules:
        - if: $[[ inputs.left ]] == $[[ inputs.right ]]
          default: same
        - if: $[[ inputs.left ]] != $[[ inputs.right ]]
          default: different
        - default: fallback
---
'number-$[[ inputs.result ]]':
  script: ['echo $[[ inputs.result ]]']"
            );
            let config = parse(
                source.as_bytes(),
                None,
                &mut Budget::default(),
                None,
                None,
                None,
                false,
            )
            .unwrap();
            assert!(
                config.contains_key(format!("number-{expected}")),
                "{left} and {right}: {config:?}"
            );
        }
    }

    #[test]
    fn default_preserves_false_and_validates_the_fallback_eagerly() {
        let fields = Interpolation::default();
        assert_eq!(
            apply_function(&Value::Null, "default('fallback')", true, &fields).unwrap(),
            "fallback"
        );
        assert_eq!(
            apply_function(&Value::Bool(false), "default('fallback')", true, &fields).unwrap(),
            Value::Bool(false)
        );
        assert!(
            apply_function(
                &Value::String("present".into()),
                "default(component.sha)",
                true,
                &fields
            )
            .unwrap_err()
            .to_string()
            .contains("unknown interpolation provided: `sha` in `component.sha`")
        );
    }

    #[test]
    fn truncation_uses_characters_and_clamps_unbounded_arguments() {
        let value = Value::String("préflight".to_owned());
        assert_eq!(
            apply_function(&value, "truncate(3, 6)", true, &Interpolation::default()).unwrap(),
            "flight"
        );
        assert_eq!(
            apply_function(
                &value,
                "truncate(0, 999999999999999999999999)",
                true,
                &Interpolation::default()
            )
            .unwrap(),
            value
        );
        assert_eq!(
            apply_function(
                &value,
                "truncate(999999999999999999999999, 1)",
                true,
                &Interpolation::default()
            )
            .unwrap(),
            ""
        );
    }

    #[test]
    fn split_retains_array_type_and_rejects_another_function_after_it() {
        let value = Value::String(" setup, , docs, ".to_owned());
        assert_eq!(
            apply_function(&value, "split(',')", true, &Interpolation::default()).unwrap(),
            Value::Sequence(vec!["setup".into(), "docs".into()])
        );
        assert!(apply_function(&value, "split(',')", false, &Interpolation::default()).is_err());
        assert!(apply_function(&value, "split('')", true, &Interpolation::default()).is_err());
        assert!(
            apply_function(
                &Value::Bool(false),
                "split(',')",
                true,
                &Interpolation::default()
            )
            .is_err()
        );
    }

    #[test]
    fn shell_escaping_matches_ruby_for_blank_newline_and_quotes() {
        assert_eq!(escape_shell_word("").unwrap(), "''");
        assert_eq!(
            escape_shell_word("blue 'owl'\nfox & hare").unwrap(),
            r"blue\ \'owl\'".to_owned() + "'\n'" + r"fox\ \&\ hare"
        );
    }

    #[test]
    fn expansion_preserves_unknown_references_and_refuses_masked_variables() {
        let variables = BTreeMap::from([
            (
                "NAME".to_owned(),
                ExpansionVariable::Plain("value".to_owned()),
            ),
            (
                "NESTED".to_owned(),
                ExpansionVariable::Plain("$NAME".to_owned()),
            ),
            ("MASK".to_owned(), ExpansionVariable::Masked),
        ]);
        let value = expand_existing(
            "$NAME/${NAME}/%NAME%/$NESTED/%UNKNOWN%/$1",
            Some(&variables),
        )
        .unwrap();
        assert_eq!(value, "value/value/value/$NAME/%UNKNOWN%/$1");
        assert!(expand_existing("literal", None).is_ok());
        assert!(
            expand_existing("$NAME", None)
                .unwrap_err()
                .is::<VariablesNeeded>()
        );
        let error = expand_existing("safe $MASK", Some(&variables)).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("masked variables cannot be expanded")
        );
    }

    #[test]
    fn repeated_interpolation_has_a_shared_size_limit() {
        let payload = "x".repeat(32 * 1024);
        let references = "  - '$[[ inputs.payload ]]'\n".repeat(70);
        let source = format!(
            "spec:\n  inputs:\n    payload:\n      default: {payload}\n---\nvalues:\n{references}"
        );
        let error = parse(
            source.as_bytes(),
            None,
            &mut Budget::default(),
            None,
            None,
            None,
            false,
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "interpolated CI configuration is too large"
        );
    }
}
