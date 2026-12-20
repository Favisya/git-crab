use regex::Regex;
use std::sync::LazyLock;

// GitLab uses working days and months, but a year is 365.25 calendar days.
const UNITS: [(&str, i32); 7] = [
    ("y", 31_557_600),
    ("mo", 576_000),
    ("w", 144_000),
    ("d", 28_800),
    ("h", 3600),
    ("m", 60),
    ("s", 1),
];

pub(super) fn parse(text: &str) -> Option<i32> {
    static PART: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^([0-9]+(?:\.[0-9]+)?|\.[0-9]+)\s*([a-z]*)").unwrap());
    let text = text.trim();
    let mut remaining = text.strip_prefix('-').unwrap_or(text);
    if remaining.is_empty() {
        return None;
    }
    if remaining.contains(':') {
        let mut seconds = 0i32;
        // Clock durations count backwards from seconds and skip weeks.
        for (index, field) in remaining.rsplit(':').enumerate() {
            let unit = [6, 5, 4, 3, 1, 0].get(index).copied()?;
            let value = field.trim().parse::<i32>().ok().filter(|n| *n >= 0)?;
            seconds = seconds.saturating_add(value.saturating_mul(UNITS[unit].1));
        }
        return Some(if text.starts_with('-') {
            -seconds
        } else {
            seconds
        });
    }
    let mut total = 0.0;
    while !remaining.is_empty() {
        let captured = PART.captures(remaining)?;
        let value: f64 = captured[1].parse().ok()?;
        let unit = match captured[2].to_ascii_lowercase().as_str() {
            "y" | "yr" | "yrs" | "year" | "years" => 0,
            "mo" | "month" | "months" => 1,
            "w" | "wk" | "wks" | "week" | "weeks" => 2,
            "d" | "day" | "days" => 3,
            "" | "h" | "hr" | "hrs" | "hour" | "hours" => 4,
            "m" | "min" | "mins" | "minute" | "minutes" => 5,
            "s" | "sec" | "secs" | "second" | "seconds" => 6,
            _ => return None,
        };
        total += value * f64::from(UNITS[unit].1);
        remaining = remaining[captured[0].len()..].trim_start();
        if let Some(rest) = remaining
            .strip_prefix(',')
            .or_else(|| remaining.strip_prefix("and "))
        {
            remaining = rest.trim_start();
        }
    }
    let seconds = total as i32;
    Some(if text.starts_with('-') {
        -seconds
    } else {
        seconds
    })
}

pub(in crate::v4::graphql) fn display(mut seconds: i32) -> Option<String> {
    let mut parts = Vec::new();
    // CE prefers calendar years only when those leave less time than working months.
    let years = seconds % UNITS[0].1 < seconds % UNITS[1].1;
    for (unit, size) in UNITS {
        if (unit == "y" && !years) || (unit == "w" && years) {
            continue;
        }
        if seconds >= size {
            parts.push(format!("{}{unit}", seconds / size));
            seconds %= size;
        }
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

#[test]
fn formats_working_days_clock_entries_and_adjustments() {
    for (input, seconds, formatted) in [
        ("1w2d3h4m5s", 212645, "1w 2d 3h 4m 5s"),
        ("1.5", 5400, "1h 30m"),
        ("1d 2 hours and 3 minutes", 36180, "1d 2h 3m"),
        ("1:30", 90, "1m 30s"),
        ("12:34:56:00", 471360, "3w 1d 2h 56m"),
        ("1.5s", 1, "1s"),
        ("4y", 126230400, "4y"),
        ("1y2mo", 32709600, "56mo 3w 6h"),
        ("1500000y", i32::MAX, "3728mo 1w 3h 14m 7s"),
    ] {
        assert_eq!(parse(input), Some(seconds));
        assert_eq!(display(seconds).as_deref(), Some(formatted));
    }
    assert_eq!(parse("-15m"), Some(-900));
    assert_eq!(display(0), None);
    for text in ["bad", "--15m", "3/4h", "1h + 2m", "1:-5", "1h3mxyz"] {
        assert_eq!(parse(text), None);
    }
}
