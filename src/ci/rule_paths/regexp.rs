use anyhow::Result;
use fancy_regex::{Error, ParseError, Regex, RegexBuilder};
use std::{
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    sync::LazyLock,
    time::{Duration, Instant},
};

use super::{COMPARISONS_LIMIT, PathRule, RegexpSyntax, RuleError};

const PATTERN_LENGTH: usize = 255;
const MAX_REPEAT: u32 = 1_000;
const MATCH_TIME: Duration = Duration::from_millis(50);
const TOTAL_TIME: Duration = Duration::from_secs(2);
const INVALID_REGEXP: &str = "is invalid or exceeds the compiled size limit";

enum CompileFailure {
    Limit(&'static str),
    Syntax(&'static str),
}

impl CompileFailure {
    fn message(&self) -> &'static str {
        match self {
            Self::Limit(message) => message,
            Self::Syntax(_) => INVALID_REGEXP,
        }
    }
}

fn bounded_regex(pattern: &str) -> Result<Regex, CompileFailure> {
    // Consume escaped characters as a unit when checking repetition and subroutines.
    static TOKENS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\\g|\\[\s\S]|\(\?([-a-zA-Z]+)[:)]|\{\s*(\d+)?\s*(?:,\s*(\d+)?\s*)?\}")
            .expect("fixed regex constraint")
    });
    for token in TOKENS.captures_iter(pattern) {
        if &token[0] == r"\g" {
            return Err(CompileFailure::Limit(
                "uses a subroutine call (\\g), which is not allowed",
            ));
        }
        if token.get(1).is_some_and(|flags| {
            flags
                .as_str()
                .chars()
                .any(|flag| !matches!(flag, 'i' | 'x' | '-'))
        }) {
            return Err(CompileFailure::Limit("uses an unsupported inline flag"));
        }
        let [lower, upper] = [2, 3].map(|index| {
            token
                .get(index)
                .map(|bound| bound.as_str().parse::<u32>().unwrap_or(u32::MAX))
        });
        if [lower, upper]
            .into_iter()
            .flatten()
            .any(|count| count > MAX_REPEAT)
        {
            return Err(CompileFailure::Limit("repeats over the 1000 limit"));
        }
        if let (Some(lower), Some(upper)) = (lower, upper)
            && lower > upper
            && !token[0].contains(char::is_whitespace)
            && !pattern.contains('#')
            && !inside_class(&pattern[..token.get(0).unwrap().start()])
        {
            return Err(CompileFailure::Syntax(
                "upper is smaller than lower in repeat range",
            ));
        }
    }
    RegexBuilder::new(pattern)
        .oniguruma_mode(true)
        .multi_line(true)
        .backtrack_limit(100_000)
        .max_prog_size(16_384)
        .delegate_size_limit(1 << 20)
        .delegate_dfa_size_limit(1 << 20)
        .build()
        .map_err(|error| match error {
            Error::ParseError(end, ParseError::InvalidClass) if end == pattern.len() => {
                CompileFailure::Syntax("premature end of char-class")
            }
            Error::ParseError(_, ParseError::UnclosedOpenParen) => {
                CompileFailure::Syntax("end pattern with unmatched parenthesis")
            }
            Error::ParseError(_, ParseError::TrailingBackslash) => {
                CompileFailure::Syntax("too short escape sequence")
            }
            Error::ParseError(offset, ParseError::GeneralParseError(_))
                if pattern.as_bytes().get(offset) == Some(&b')') =>
            {
                CompileFailure::Syntax("unmatched close parenthesis")
            }
            Error::ParseError(0, ParseError::TargetNotRepeatable) => {
                CompileFailure::Syntax("target of repeat operator is not specified")
            }
            Error::CompileError(error) => match error.as_ref() {
                fancy_regex::CompileError::InnerError(error)
                    if error.syntax_error().is_some_and(|syntax| {
                        syntax.to_string().ends_with(
                            "error: invalid character class range, the start must be <= the end",
                        )
                    }) =>
                {
                    CompileFailure::Syntax("empty range in char class")
                }
                _ => CompileFailure::Limit(INVALID_REGEXP),
            },
            _ => CompileFailure::Limit(INVALID_REGEXP),
        })
}

// Oniguruma accepts reversed intervals as possessive repetition. Ruby rejects
// them, but the same braces inside a character class are ordinary literals.
fn inside_class(prefix: &str) -> bool {
    let mut chars = prefix.chars().peekable();
    let mut depth = 0usize;
    while let Some(character) = chars.next() {
        match character {
            '\\' => {
                chars.next();
            }
            '[' => {
                depth += 1;
                chars.next_if_eq(&'^');
                chars.next_if_eq(&']');
            }
            ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth != 0
}

pub(super) fn validate(pattern: &str, rule: PathRule) -> Result<()> {
    anyhow::ensure!(
        pattern.chars().count() <= PATTERN_LENGTH,
        "{}:regexp is too long (maximum is {PATTERN_LENGTH} characters)",
        rule.name()
    );
    bounded_regex(pattern)
        .map(|_| ())
        .map_err(|error| match error {
            CompileFailure::Syntax(diagnostic) => RegexpSyntax {
                rule: rule.name().trim_start_matches("rules:"),
                pattern: pattern.to_owned(),
                diagnostic,
                message: format!("{}:regexp {INVALID_REGEXP}", rule.name()),
            }
            .into(),
            CompileFailure::Limit(message) => anyhow::anyhow!("{}:regexp {message}", rule.name()),
        })
}

pub(super) fn matches(pattern: &str, paths: &[PathBuf], rule: PathRule) -> Result<bool> {
    // Error diagnostics must never render a pattern expanded from CI variables.
    let error = |message: &str| RuleError(format!("{}:regexp {message}", rule.name()));
    if pattern.chars().count() > PATTERN_LENGTH {
        return Err(
            error("is too long (maximum is 255 characters after variable expansion)").into(),
        );
    }
    if paths.len() > COMPARISONS_LIMIT {
        return Ok(true);
    }
    let regex = bounded_regex(pattern).map_err(|failure| error(failure.message()))?;
    let deadline = Instant::now() + TOTAL_TIME;
    for path in paths {
        let started = Instant::now();
        if started >= deadline {
            return Err(error("exceeded the time budget (2s) while evaluating paths").into());
        }
        let matched = regex
            .is_match(path.as_os_str().as_bytes())
            .map_err(|_| error("exceeded the backtracking limit"))?;
        if started.elapsed() > MATCH_TIME {
            return Err(error("timed out (over 0.05s on a single path)").into());
        }
        if matched {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_unicode_paths_and_ruby_style_anchors() {
        let paths = [
            PathBuf::from("src/été.rb"),
            PathBuf::from("prefix\nline.txt"),
        ];
        assert!(
            matches(
                r"\A(?!docs/)src/(?<=src/)\p{L}+\.rb\z",
                &paths,
                PathRule::Changes
            )
            .unwrap()
        );
        assert!(matches(r"^line\.txt$", &paths, PathRule::Exists).unwrap());
        assert!(!matches(r"\Aline\.txt\z", &paths, PathRule::Exists).unwrap());
    }

    #[test]
    fn bounds_configuration_and_runtime_expansion() {
        assert!(validate(r"\A(?<name>file)\g<name>\z", PathRule::Exists).is_err());
        assert!(validate(r"a{,1001}", PathRule::Changes).is_err());
        assert!(validate(r"file\{1001\}", PathRule::Changes).is_ok());
        assert!(validate("(?m:.)", PathRule::Exists).is_err());
        assert!(validate("a{2,1}", PathRule::Changes).is_err());
        assert!(validate("a[{2,1}]", PathRule::Changes).is_ok());
        let error =
            matches(&"r".repeat(256), &[PathBuf::from("file")], PathRule::Exists).unwrap_err();
        assert!(error.is::<RuleError>());
        assert!(
            error
                .to_string()
                .contains("255 characters after variable expansion")
        );
    }
}
