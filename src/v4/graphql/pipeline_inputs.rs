use super::{ApiRequest, CiInputsValue, Error, Project, Result, graphql_error};
use crate::{
    access::Permission,
    ci::{InputCondition, input_condition_tree, inputs, job_inputs},
    repository::Repo,
    v4::pipeline_create,
};
use async_graphql::{Enum, SimpleObject};
use axum::http::StatusCode;
use serde::Serialize;
use yaml_serde::Value;

#[derive(Clone, Copy, Eq, PartialEq, Enum)]
enum CiInputsType {
    String,
    Boolean,
    Number,
    Array,
}

impl From<inputs::Kind> for CiInputsType {
    fn from(kind: inputs::Kind) -> Self {
        match kind {
            inputs::Kind::String => Self::String,
            inputs::Kind::Boolean => Self::Boolean,
            inputs::Kind::Number => Self::Number,
            inputs::Kind::Array => Self::Array,
        }
    }
}

#[derive(SimpleObject)]
pub(super) struct CiInputsSpec {
    name: String,
    #[graphql(name = "type")]
    kind: CiInputsType,
    description: Option<String>,
    required: bool,
    default: Option<CiInputsValue>,
    options: Option<CiInputsValue>,
    regex: Option<String>,
    rules: Option<Vec<CiInputsRule>>,
}

#[derive(SimpleObject)]
struct CiInputsRule {
    #[graphql(name = "if")]
    condition: Option<String>,
    condition_tree: Option<CiInputsCondition>,
    default: Option<CiInputsValue>,
    options: Option<Vec<Option<CiInputsValue>>>,
}

#[derive(SimpleObject)]
struct CiInputsCondition {
    operator: &'static str,
    field: Option<String>,
    value: Option<CiInputsValue>,
    children: Option<Vec<CiInputsCondition>>,
}

impl From<InputCondition> for CiInputsCondition {
    fn from(condition: InputCondition) -> Self {
        Self {
            operator: condition.operator,
            field: condition.field,
            value: condition.value.map(CiInputsValue),
            children: condition
                .children
                .map(|children| children.into_iter().map(Self::from).collect()),
        }
    }
}

fn input_value(value: impl Serialize) -> Result<Option<CiInputsValue>> {
    let value = serde_json::to_value(value).map_err(|error| Error::new(error.to_string()))?;
    Ok((!value.is_null()).then_some(CiInputsValue(value)))
}

impl TryFrom<inputs::Rule> for CiInputsRule {
    type Error = Error;

    fn try_from(rule: inputs::Rule) -> Result<Self> {
        let condition_tree = rule
            .condition
            .as_deref()
            .map(input_condition_tree)
            .transpose()
            .map_err(|error| Error::new(format!("Invalid expression in rule: {error}")))?
            .flatten()
            .map(CiInputsCondition::from);
        let options = rule
            .options
            .map(|options| {
                options
                    .into_iter()
                    .map(input_value)
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?;
        Ok(Self {
            condition: rule.condition,
            condition_tree,
            default: input_value(rule.default)?,
            options,
        })
    }
}

impl TryFrom<inputs::Definition> for CiInputsSpec {
    type Error = Error;

    fn try_from(definition: inputs::Definition) -> Result<Self> {
        let spec = definition.spec;
        let required =
            definition.default.is_none() && spec.rules.as_ref().is_none_or(Vec::is_empty);
        let rules = spec
            .rules
            .map(|rules| {
                rules
                    .into_iter()
                    .map(CiInputsRule::try_from)
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?;
        Ok(Self {
            name: definition.name,
            kind: spec.kind.into(),
            description: spec.description,
            required,
            default: input_value(definition.default.unwrap_or(Value::Null))?,
            options: input_value(spec.options)?,
            regex: spec.regex,
            rules,
        })
    }
}

impl From<(String, job_inputs::Specification)> for CiInputsSpec {
    fn from((name, spec): (String, job_inputs::Specification)) -> Self {
        Self {
            name,
            kind: spec.kind.into(),
            description: spec.description,
            required: false,
            default: (!spec.default.is_null()).then_some(CiInputsValue(spec.default)),
            options: spec
                .options
                .map(|values| CiInputsValue(serde_json::Value::Array(values))),
            regex: spec.regex,
            rules: None,
        }
    }
}

pub(super) async fn preview(
    request: &ApiRequest,
    project: &Project,
    reference: &str,
) -> Result<Option<Vec<CiInputsSpec>>> {
    let permission = Permission::from_role(&project.role).map_err(graphql_error)?;
    if permission < Permission::Write {
        return Ok(None);
    }
    let repo = Repo::authorized(&request.app, request.actor.clone(), project.id, permission)
        .map_err(graphql_error)?;
    let (_, sha, _) = pipeline_create::resolve_ref(&repo, reference)
        .await
        .map_err(|error| {
            if error.0 == StatusCode::BAD_REQUEST {
                Error::new("The branch or tag does not exist")
            } else {
                graphql_error(error)
            }
        })?;
    let definitions = inputs::definitions(&request.app, &repo, &sha)
        .await
        .map_err(|error| Error::new(error.to_string()))?;
    Ok(Some(
        definitions
            .into_iter()
            .map(CiInputsSpec::try_from)
            .collect::<Result<Vec<_>>>()?,
    ))
}
