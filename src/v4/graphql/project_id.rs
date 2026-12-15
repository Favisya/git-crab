use async_graphql::{InputValueError, InputValueResult, Scalar, ScalarType, Value};

const PREFIX: &str = "gid://gitlab/Project/";

pub(in crate::v4) struct ProjectId(i64);

impl ProjectId {
    pub(in crate::v4) fn number(&self) -> i64 {
        self.0
    }
}

#[Scalar(name = "ProjectID")]
impl ScalarType for ProjectId {
    fn parse(value: Value) -> InputValueResult<Self> {
        let Value::String(value) = value else {
            return Err(InputValueError::expected_type(value));
        };
        value
            .strip_prefix(PREFIX)
            .and_then(|id| id.parse().ok())
            .filter(|id| *id > 0)
            .map(Self)
            .ok_or_else(|| InputValueError::custom("Invalid Project global ID"))
    }

    fn to_value(&self) -> Value {
        Value::String(format!("{PREFIX}{}", self.0))
    }
}
