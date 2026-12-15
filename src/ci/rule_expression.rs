use anyhow::{Context, Result, bail, ensure};
use regex::{Regex, RegexBuilder};
use std::collections::BTreeMap;
use yaml_serde::Value;

enum Token {
    Variable(String),
    Input(String),
    Text(String),
    Boolean(bool),
    Pattern(Regex),
    Null,
    Equal,
    NotEqual,
    Match,
    NotMatch,
    And,
    Or,
    Not,
    Open,
    Close,
}

fn delimited(text: &str, delimiter: char) -> Result<(String, &str)> {
    let mut value = String::new();
    let mut escaped = false;
    for (index, character) in text.char_indices() {
        if escaped {
            if character != delimiter {
                value.push('\\');
            }
            value.push(character);
            escaped = false;
        } else if character == delimiter {
            return Ok((value, &text[index + character.len_utf8()..]));
        } else if character == '\\' {
            escaped = true;
        } else {
            value.push(character);
        }
    }
    bail!("unterminated string or pattern in CI rule")
}

fn tokenize(mut expression: &str, inputs: bool) -> Result<Vec<Token>> {
    ensure!(expression.len() <= 4096, "CI rule expression is too long");
    let mut tokens = Vec::new();
    while let Some(first) = expression.trim_start().chars().next() {
        expression = expression.trim_start();
        let tail = &expression[first.len_utf8()..];
        let (token, next) = match first {
            '$' if inputs && tail.starts_with("[[") => {
                let (reference, next) = tail[2..]
                    .split_once("]]")
                    .context("missing ']]' after input reference in CI rule")?;
                let name = reference.trim().strip_prefix("inputs.").filter(|name| {
                    !name.is_empty()
                        && name
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
                });
                (
                    Token::Input(name.context("invalid input reference in CI rule")?.into()),
                    next,
                )
            }
            '$' => {
                let length = tail
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                    .count();
                ensure!(length != 0, "missing variable name in CI rule");
                (Token::Variable(tail[..length].to_owned()), &tail[length..])
            }
            '\'' | '"' => {
                let (value, next) = delimited(tail, first)?;
                (Token::Text(value), next)
            }
            '/' => {
                let (pattern, next) = delimited(tail, '/')?;
                ensure!(
                    pattern.len() > 1,
                    "CI rule regex must contain more than one character"
                );
                let (ignore_case, next) = next
                    .strip_prefix('i')
                    .map_or((false, next), |rest| (true, rest));
                let regex = RegexBuilder::new(&pattern)
                    .case_insensitive(ignore_case)
                    .size_limit(256 * 1024)
                    .build()
                    .context("invalid CI rule regular expression")?;
                (Token::Pattern(regex), next)
            }
            '(' => (Token::Open, tail),
            ')' => (Token::Close, tail),
            't' if expression.starts_with("true") => (Token::Boolean(true), &expression[4..]),
            'f' if expression.starts_with("false") => (Token::Boolean(false), &expression[5..]),
            _ => [
                ("==", Token::Equal),
                ("!=", Token::NotEqual),
                ("=~", Token::Match),
                ("!~", Token::NotMatch),
                ("&&", Token::And),
                ("||", Token::Or),
                ("!", Token::Not),
                ("null", Token::Null),
            ]
            .into_iter()
            .find_map(|(symbol, token)| expression.strip_prefix(symbol).map(|next| (token, next)))
            .context("unexpected token in CI rule expression")?,
        };
        tokens.push(token);
        ensure!(tokens.len() <= 256, "CI rule expression is too complex");
        expression = next;
    }
    Ok(tokens)
}

enum Variables<'a> {
    Job(&'a BTreeMap<&'a str, &'a str>),
    Inputs(&'a BTreeMap<&'a str, &'a Value>),
    InputTree,
}

pub(crate) struct InputCondition {
    pub operator: &'static str,
    pub field: Option<String>,
    pub value: Option<serde_json::Value>,
    pub children: Option<Vec<InputCondition>>,
}

impl InputCondition {
    fn comparison(operator: &'static str, left: Option<&Token>, right: Option<&Token>) -> Self {
        Self {
            operator,
            field: match left {
                Some(Token::Input(name)) => Some(name.clone()),
                _ => None,
            },
            value: match right {
                Some(Token::Text(text)) => Some(text.clone().into()),
                Some(Token::Boolean(value)) => Some((*value).into()),
                _ => None,
            },
            children: None,
        }
    }

    fn group(operator: &'static str, left: Option<Self>, right: Option<Self>) -> Self {
        let mut children = Vec::new();
        for child in left.into_iter().chain(right) {
            if child.operator == operator {
                children.extend(child.children.into_iter().flatten());
            } else {
                children.push(child);
            }
        }
        Self {
            operator,
            field: None,
            value: None,
            children: Some(children),
        }
    }
}

struct Outcome<'a> {
    value: Operand<'a>,
    token: Option<&'a Token>,
    tree: Option<InputCondition>,
}

impl From<bool> for Outcome<'_> {
    fn from(value: bool) -> Self {
        Self {
            value: Operand::Boolean(value),
            token: None,
            tree: None,
        }
    }
}

#[derive(PartialEq)]
enum Operand<'a> {
    Missing,
    Text(&'a str),
    Boolean(bool),
    Typed(&'a Value),
}

impl Operand<'_> {
    fn truthy(&self) -> bool {
        !matches!(self, Self::Missing | Self::Boolean(false))
    }

    fn present(&self) -> bool {
        match self {
            Self::Missing => false,
            Self::Text(text) => !text.trim().is_empty(),
            Self::Boolean(value) => *value,
            Self::Typed(Value::Sequence(value)) => !value.is_empty(),
            Self::Typed(Value::Mapping(value)) => !value.is_empty(),
            Self::Typed(_) => true,
        }
    }

    fn equals(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Boolean(value), Self::Text(text)) | (Self::Text(text), Self::Boolean(value)) => {
                *text == if *value { "true" } else { "false" }
            }
            (Self::Typed(Value::Number(left)), Self::Typed(Value::Number(right)))
                if left.is_f64() != right.is_f64() =>
            {
                let (float, integer) = if left.is_f64() {
                    (left, right)
                } else {
                    (right, left)
                };
                let integer = integer
                    .as_u64()
                    .map(i128::from)
                    .or_else(|| integer.as_i64().map(i128::from));
                // Converting the integer to f64 would lose precision above 2^53.
                float
                    .as_f64()
                    .is_some_and(|float| float.fract() == 0.0 && Some(float as i128) == integer)
            }
            (Self::Typed(Value::Sequence(left)), Self::Typed(Value::Sequence(right))) => {
                left.len() == right.len()
                    && left
                        .iter()
                        .zip(right)
                        .all(|(left, right)| Operand::Typed(left).equals(&Operand::Typed(right)))
            }
            _ => self == other,
        }
    }

    fn matches(&self, regex: &Regex) -> bool {
        match self {
            Self::Missing => regex.is_match(""),
            Self::Text(text) => regex.is_match(text),
            Self::Boolean(value) => regex.is_match(if *value { "true" } else { "false" }),
            Self::Typed(Value::Number(value)) => regex.is_match(&value.to_string()),
            Self::Typed(_) => false,
        }
    }
}

struct Parser<'a> {
    tokens: std::iter::Peekable<std::slice::Iter<'a, Token>>,
    variables: Variables<'a>,
}

impl<'a> Parser<'a> {
    fn value(&self, token: &'a Token) -> Result<Operand<'a>> {
        Ok(match token {
            Token::Variable(name) => match self.variables {
                Variables::Job(variables) => variables
                    .get(name.as_str())
                    .map_or(Operand::Missing, |value| Operand::Text(value)),
                Variables::Inputs(_) | Variables::InputTree => Operand::Missing,
            },
            Token::Input(name) => match self.variables {
                Variables::Inputs(variables) => match variables.get(name.as_str()) {
                    None | Some(Value::Null) => Operand::Missing,
                    Some(Value::String(value)) => Operand::Text(value),
                    Some(Value::Bool(value)) => Operand::Boolean(*value),
                    Some(value) => Operand::Typed(value),
                },
                Variables::InputTree => Operand::Missing,
                Variables::Job(_) => bail!("unexpected input reference in CI rule"),
            },
            Token::Text(value) => Operand::Text(value),
            Token::Boolean(value) => Operand::Boolean(*value),
            Token::Null => Operand::Missing,
            _ => bail!("invalid operand in CI rule"),
        })
    }

    fn expression(&mut self, depth: usize) -> Result<Outcome<'a>> {
        ensure!(depth <= 32, "too many nested CI rule groups");
        let mut left = self.conjunction(depth)?;
        while matches!(self.tokens.peek(), Some(Token::Or)) {
            self.tokens.next();
            let right = self.conjunction(depth)?;
            // Ruby's logical operators return an operand and treat empty strings as truthy.
            if !left.value.truthy() {
                left.value = right.value;
            }
            left.token = None;
            if matches!(self.variables, Variables::InputTree) {
                left.tree = Some(InputCondition::group("OR", left.tree, right.tree));
            }
        }
        Ok(left)
    }

    fn conjunction(&mut self, depth: usize) -> Result<Outcome<'a>> {
        let mut left = self.condition(depth)?;
        while matches!(self.tokens.peek(), Some(Token::And)) {
            self.tokens.next();
            let right = self.condition(depth)?;
            if left.value.truthy() {
                left.value = right.value;
            }
            left.token = None;
            if matches!(self.variables, Variables::InputTree) {
                left.tree = Some(InputCondition::group("AND", left.tree, right.tree));
            }
        }
        Ok(left)
    }

    fn condition(&mut self, depth: usize) -> Result<Outcome<'a>> {
        let left = self.prefix(depth)?;
        let operation = match self.tokens.peek() {
            Some(Token::Equal | Token::NotEqual | Token::Match | Token::NotMatch) => {
                self.tokens.next().unwrap()
            }
            _ => return Ok(left),
        };
        if matches!(operation, Token::Match | Token::NotMatch) {
            let Some(Token::Pattern(regex)) = self.tokens.next() else {
                bail!("CI rule matching expects a regex literal")
            };
            let matched = left.value.matches(regex);
            return Ok((matched != matches!(operation, Token::NotMatch)).into());
        }
        let right = self.prefix(depth)?;
        let equality = matches!(operation, Token::Equal);
        let mut outcome = Outcome::from(left.value.equals(&right.value) == equality);
        if matches!(self.variables, Variables::InputTree) {
            outcome.tree = Some(InputCondition::comparison(
                if equality { "equals" } else { "not_equals" },
                left.token,
                right.token,
            ));
        }
        Ok(outcome)
    }

    fn prefix(&mut self, depth: usize) -> Result<Outcome<'a>> {
        let mut negations = 0;
        while self
            .tokens
            .next_if(|token| matches!(token, Token::Not))
            .is_some()
        {
            negations += 1;
        }
        let mut outcome = match self.tokens.next() {
            Some(Token::Open) => {
                let inner = self.expression(depth + 1)?;
                ensure!(
                    matches!(self.tokens.next(), Some(Token::Close)),
                    "missing ')' in CI rule"
                );
                inner
            }
            Some(token) => Outcome {
                value: self.value(token)?,
                token: Some(token),
                tree: None,
            },
            None => bail!("missing operand in CI rule"),
        };
        for _ in 0..negations {
            outcome = (!outcome.value.present()).into();
        }
        Ok(outcome)
    }
}

pub(super) fn evaluate(expression: &str, variables: &BTreeMap<&str, &str>) -> Result<bool> {
    Ok(parse_with(expression, Variables::Job(variables))?.0)
}

pub(super) fn evaluate_inputs(expression: &str, values: &BTreeMap<&str, &Value>) -> Result<bool> {
    Ok(parse_with(expression, Variables::Inputs(values))?.0)
}

pub(crate) fn input_condition_tree(expression: &str) -> Result<Option<InputCondition>> {
    Ok(parse_with(expression, Variables::InputTree)?.1)
}

fn parse_with(
    expression: &str,
    variables: Variables<'_>,
) -> Result<(bool, Option<InputCondition>)> {
    let tokens = tokenize(expression, !matches!(variables, Variables::Job(_)))?;
    let mut parser = Parser {
        tokens: tokens.iter().peekable(),
        variables,
    };
    let matches = parser.expression(0)?;
    ensure!(
        parser.tokens.next().is_none(),
        "unexpected token after CI rule expression"
    );
    Ok((matches.value.present(), matches.tree))
}

#[cfg(test)]
mod tests {
    use super::{Value, evaluate, evaluate_inputs};
    use std::collections::BTreeMap;

    #[test]
    fn evaluates_groups_precedence_and_missing_values() {
        let vars = BTreeMap::from([("BRANCH", "Change-12"), ("EMPTY", "")]);
        for expression in [
            "$BRANCH =~ /^change-[0-9]+$/i && ($MISSING == null || $EMPTY)",
            "$EMPTY == \"\" && $EMPTY != null && $MISSING != \"\"",
            "$BRANCH || $EMPTY && $MISSING",
            "$BRANCH == $BRANCH && $BRANCH !~ /other/",
        ] {
            assert!(evaluate(expression, &vars).unwrap(), "{expression}");
        }
        assert!(!evaluate("($BRANCH || $EMPTY) && $MISSING", &vars).unwrap());
        for expression in [
            "$BRANCH = 'bad'",
            "$BRANCH ||",
            "($BRANCH",
            "$BRANCH =~ /./",
        ] {
            assert!(evaluate(expression, &vars).is_err(), "{expression}");
        }
    }

    #[test]
    fn negates_operands_using_ce_precedence_and_presence() {
        let vars = BTreeMap::from([
            ("FLAG", "false"),
            ("ZERO", "0"),
            ("EMPTY", ""),
            ("SPACES", "  "),
        ]);
        for (expression, expected) in [
            ("!$MISSING", true),
            ("!$FLAG", false),
            ("!$ZERO", false),
            ("!$EMPTY", true),
            ("!$SPACES", true),
            ("!$FLAG == false", true),
            ("false == !$FLAG", true),
            ("!($FLAG == 'true' || $EMPTY)", true),
            ("!($EMPTY && $FLAG)", false),
            ("!($EMPTY || $FLAG)", true),
            ("!$MISSING || $FLAG && !$EMPTY", true),
            ("!!$FLAG", true),
            ("!!$MISSING", false),
            ("$FLAG != 'true'", true),
            ("$FLAG !~ /^true$/", true),
            ("!$FLAG !~ /^false$/", false),
            ("!($MISSING =~ /^$/)", false),
            ("!($MISSING !~ /^$/)", true),
        ] {
            assert_eq!(
                evaluate(expression, &vars).unwrap(),
                expected,
                "{expression}"
            );
        }
        for expression in ["!", "!()", "!($FLAG", "$FLAG == !", "$FLAG ! $EMPTY"] {
            assert!(evaluate(expression, &vars).is_err(), "{expression}");
        }
    }

    #[test]
    fn evaluates_input_conditions_in_their_own_context() {
        let tier = Value::String("primary".into());
        let disabled = Value::Bool(false);
        let values = BTreeMap::from([("pool-name", &tier), ("publish", &disabled)]);
        for expression in [
            "$[[ inputs.pool-name ]] == 'primary' && $[[ inputs.publish ]] == false",
            "$[[ inputs.publish ]] == 'false' || $[[ inputs.unknown ]] != null",
            "$[[ inputs.publish ]] != '' && $[[ inputs.unknown ]] == null",
            "($[[ inputs.publish ]] || $[[ inputs.pool-name ]]) && $CI_JOB_ID == null",
            "!$[[ inputs.publish ]] && !!$[[ inputs.pool-name ]]",
        ] {
            assert!(
                evaluate_inputs(expression, &values).unwrap(),
                "{expression}"
            );
        }
        assert!(!evaluate_inputs("$[[ inputs.publish ]]", &values).unwrap());
        assert!(evaluate("$[[ inputs.publish ]] == false", &BTreeMap::new()).is_err());
    }

    #[test]
    fn compares_array_inputs_in_order_and_preserves_numeric_precision() {
        for (left, right, equal) in [
            ("[1, -2]", "[1.0, -2.0]", true),
            ("[[1], 2]", "[[1.0], 2]", true),
            ("[1, 2]", "[2.0, 1.0]", false),
            ("[9007199254740993]", "[9007199254740992.0]", false),
            ("[1, true]", "[1, 'true']", false),
        ] {
            let left: Value = yaml_serde::from_str(left).unwrap();
            let right: Value = yaml_serde::from_str(right).unwrap();
            let values = BTreeMap::from([("left", &left), ("right", &right)]);
            assert_eq!(
                evaluate_inputs("$[[ inputs.left ]] == $[[ inputs.right ]]", &values).unwrap(),
                equal,
                "{left:?} == {right:?}"
            );
            assert_eq!(
                evaluate_inputs("$[[ inputs.left ]] != $[[ inputs.right ]]", &values).unwrap(),
                !equal,
                "{left:?} != {right:?}"
            );
        }
    }
}
