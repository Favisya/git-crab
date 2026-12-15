use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use std::sync::LazyLock;

pub(crate) const DEFAULT: &str = "30 days";

pub(crate) fn seconds(duration: &str) -> Result<Option<f64>> {
    let seconds = parse_seconds(duration)?;
    if let Some(total) = seconds {
        ensure!(
            total > 0.0 && total <= 31557600.0 * 1000.0,
            "invalid artifact duration"
        );
    }
    Ok(seconds)
}

pub(super) fn parse_seconds(duration: &str) -> Result<Option<f64>> {
    static COMPONENT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^([0-9]+(?:\.[0-9]+)?)[ \t]*([a-z]+)").unwrap());
    ensure!(
        duration.len() <= 255 && !duration.chars().any(char::is_control),
        "invalid artifact duration"
    );
    let duration = duration.trim();
    if duration.eq_ignore_ascii_case("never") {
        return Ok(None);
    }
    let total = if duration.contains(':') {
        let parts: Vec<_> = duration.split(':').collect();
        ensure!((2..=3).contains(&parts.len()), "invalid artifact duration");
        let mut total = 0.0;
        for part in parts {
            total = total * 60.0 + part.parse::<f64>().context("invalid artifact duration")?;
        }
        total
    } else if let Ok(seconds) = duration.parse::<f64>() {
        seconds
    } else {
        let mut total = 0.0;
        let mut remaining = duration;
        while !remaining.is_empty() {
            let fields = COMPONENT
                .captures(remaining)
                .context("invalid artifact duration")?;
            let multiplier = match fields[2].to_ascii_lowercase().as_str() {
                "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
                "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
                "h" | "hr" | "hrs" | "hour" | "hours" => 3600.0,
                "d" | "day" | "days" => 86400.0,
                "w" | "wk" | "wks" | "week" | "weeks" => 604800.0,
                "mo" | "mos" | "month" | "months" => 2592000.0,
                "y" | "yr" | "yrs" | "year" | "years" => 31557600.0,
                _ => bail!("invalid artifact duration"),
            };
            total += fields[1].parse::<f64>()? * multiplier;
            remaining = remaining[fields.get(0).unwrap().end()..].trim_start();
            if let Some(rest) = remaining.strip_prefix(',') {
                remaining = rest.trim_start();
            }
            if let Some(rest) = remaining.strip_prefix("and ") {
                remaining = rest.trim_start();
            }
        }
        total
    };
    ensure!(total.is_finite(), "invalid artifact duration");
    Ok(Some(total))
}

#[cfg(test)]
mod tests {
    use super::seconds;

    #[test]
    fn parses_compound_colon_fractional_and_unlimited_retention() {
        for (input, seconds_expected) in [
            ("45", 45.0),
            ("1h30m", 5400.0),
            ("01:30", 90.0),
            ("2 weeks and 3 days", 1468800.0),
            ("0.5 seconds", 0.5),
        ] {
            assert_eq!(seconds(input).unwrap(), Some(seconds_expected), "{input}");
        }
        assert_eq!(seconds("NeVeR").unwrap(), None);
        for input in ["0", "broken", "NaN", "-2h", "5 centuries", ""] {
            assert!(seconds(input).is_err(), "{input}");
        }
    }
}
