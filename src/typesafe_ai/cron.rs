//! Cron schedule translation.
//!
//! The System One API only answers `noul`, `choice` and `score` questions; it
//! has no free-text output type, so a cron expression cannot be produced by
//! JEV. Translation of the verbatim `when` parameter happens here instead:
//! deterministic phrases first (cheap, auditable and safe to auto-execute), and
//! an LLM fallback owned by the caller for anything else.
//!
//! A translated expression is always a standard five-field cron
//! (`minute hour day-of-month month day-of-week`).
use regex::Regex;
use std::sync::LazyLock;

/// Weekday names, abbreviated or full, mapped to their cron day-of-week value.
const WEEKDAYS: [(&str, &str); 7] = [
    ("sun", "0"),
    ("mon", "1"),
    ("tue", "2"),
    ("wed", "3"),
    ("thu", "4"),
    ("fri", "5"),
    ("sat", "6"),
];

/// Translate a natural-language schedule into a five-field cron expression.
///
/// Returns `None` when the phrase is not recognised. A string that is already a
/// valid five-field cron expression is returned unchanged. The parser is
/// deliberately conservative: an unrecognised phrase must fall back to human
/// confirmation rather than guess a schedule.
pub fn translate(when: &str) -> Option<String> {
    let text = normalize(when);
    if text.is_empty() {
        return None;
    }
    if is_cron_expression(&text) {
        return Some(text);
    }

    if let Some(caps) = RE_EVERY_MINUTES.captures(&text) {
        let step: u32 = caps[1].parse().ok()?;
        return (1..=59)
            .contains(&step)
            .then(|| format!("*/{step} * * * *"));
    }
    if RE_MINUTELY.is_match(&text) {
        return Some("* * * * *".to_string());
    }
    if let Some(caps) = RE_EVERY_HOURS.captures(&text) {
        let step: u32 = caps[1].parse().ok()?;
        return (1..=23)
            .contains(&step)
            .then(|| format!("0 */{step} * * *"));
    }
    if RE_HOURLY.is_match(&text) {
        return Some("0 * * * *".to_string());
    }
    if RE_WEEKDAYS.is_match(&text) {
        let (hour, minute) = parse_time(time_after_at(&text).unwrap_or("midnight"))?;
        return Some(format!("{minute} {hour} * * 1-5"));
    }
    if RE_WEEKENDS.is_match(&text) {
        let (hour, minute) = parse_time(time_after_at(&text).unwrap_or("midnight"))?;
        return Some(format!("{minute} {hour} * * 0,6"));
    }
    if let Some(caps) = RE_WEEKDAY.captures(&text) {
        let weekday = weekday_number(&caps[1])?;
        let (hour, minute) = parse_time(caps.get(2).map(|m| m.as_str()).unwrap_or("midnight"))?;
        return Some(format!("{minute} {hour} * * {weekday}"));
    }
    if let Some(caps) = RE_MONTHLY.captures(&text) {
        let day: u32 = caps
            .get(1)
            .map(|m| m.as_str().parse().ok())
            .unwrap_or(Some(1))?;
        if !(1..=31).contains(&day) {
            return None;
        }
        let (hour, minute) = parse_time(caps.get(2).map(|m| m.as_str()).unwrap_or("midnight"))?;
        return Some(format!("{minute} {hour} {day} * *"));
    }
    if let Some(caps) = RE_DAILY.captures(&text) {
        let (hour, minute) = parse_time(caps.get(1).map(|m| m.as_str()).unwrap_or("midnight"))?;
        return Some(format!("{minute} {hour} * * *"));
    }
    if let Some(caps) = RE_AT_TIME.captures(&text) {
        let (hour, minute) = parse_time(&caps[1])?;
        return Some(format!("{minute} {hour} * * *"));
    }
    None
}

/// Extract the first valid five-field cron expression from a model answer.
///
/// Models occasionally wrap the expression in backticks, quotes, a `cron:`
/// prefix or a code fence. Anything that is not itself a valid expression is
/// discarded; the caller must fall back to confirmation.
pub fn extract_expression(answer: &str) -> Option<String> {
    answer.lines().find_map(|line| {
        let line = line.trim();
        let line = line.strip_prefix("cron:").unwrap_or(line).trim();
        let line = line
            .trim_matches(|c: char| c == '`' || c == '"' || c == '\'')
            .trim();
        is_cron_expression(line).then(|| line.to_string())
    })
}

/// Is `expression` a valid five-field cron expression?
///
/// This is intentionally stricter than a character whitelist: each field is
/// checked for valid ranges (and the day-of-week field also accepts `?`).
pub fn is_cron_expression(expression: &str) -> bool {
    let fields: Vec<&str> = expression.split_whitespace().collect();
    fields.len() == 5
        && valid_field(fields[0], 0, 59, false)
        && valid_field(fields[1], 0, 23, false)
        && valid_field(fields[2], 1, 31, false)
        && valid_field(fields[3], 1, 12, false)
        && valid_field(fields[4], 0, 7, true)
}

fn normalize(when: &str) -> String {
    when.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn weekday_number(name: &str) -> Option<&'static str> {
    let name = name.get(..3).unwrap_or(name);
    WEEKDAYS
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, number)| *number)
}

/// The text after `at`, if one is present. Used for `weekdays`/`weekends`,
/// whose regex only needs to establish the prefix.
fn time_after_at(text: &str) -> Option<&str> {
    text.split_once(" at ").map(|(_, time)| time)
}

fn valid_field(field: &str, min: u32, max: u32, allow_question: bool) -> bool {
    !field.is_empty()
        && field
            .split(',')
            .all(|item| valid_item(item, min, max, allow_question))
}

fn valid_item(item: &str, min: u32, max: u32, allow_question: bool) -> bool {
    let (base, step) = match item.split_once('/') {
        Some((base, step)) => (base, Some(step)),
        None => (item, None),
    };
    if let Some(step) = step {
        match step.parse::<u32>() {
            Ok(step) if step >= 1 && step <= max => {}
            _ => return false,
        }
    }
    if base == "*" || (allow_question && base == "?") {
        return true;
    }
    let (low, high) = match base.split_once('-') {
        Some((low, high)) => (low, high),
        None => (base, base),
    };
    let parse = |value: &str| {
        value
            .parse::<u32>()
            .ok()
            .filter(|value| *value >= min && *value <= max)
    };
    match (parse(low), parse(high)) {
        (Some(low), Some(high)) => low <= high,
        _ => false,
    }
}

fn parse_time(value: &str) -> Option<(u32, u32)> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("noon") {
        return Some((12, 0));
    }
    if value.eq_ignore_ascii_case("midnight") {
        return Some((0, 0));
    }
    let caps = RE_TIME.captures(value)?;
    let mut hour: u32 = caps[1].parse().ok()?;
    let minute: u32 = caps
        .get(2)
        .map(|minute| minute.as_str().parse().ok())
        .unwrap_or(Some(0))?;
    if let Some(meridiem) = caps.get(3) {
        if hour == 0 || hour > 12 {
            return None;
        }
        if meridiem.as_str() == "pm" && hour != 12 {
            hour += 12;
        }
        if meridiem.as_str() == "am" && hour == 12 {
            hour = 0;
        }
    }
    (hour <= 23 && minute <= 59).then_some((hour, minute))
}

const WEEKDAY_PATTERN: &str = r"(sun(?:day)?|mon(?:day)?|tue(?:sday)?|wed(?:nesday)?|thu(?:rsday)?|fri(?:day)?|sat(?:urday)?)";

static RE_EVERY_MINUTES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:every|each)\s+(\d{1,2})\s+minutes?$").expect("valid regex"));
static RE_MINUTELY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:every\s+minute|each\s+minute|minutely)$").expect("valid regex")
});
static RE_EVERY_HOURS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:every|each)\s+(\d{1,2})\s+hours?$").expect("valid regex"));
static RE_HOURLY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:every\s+hour|each\s+hour|hourly)$").expect("valid regex"));
static RE_WEEKDAYS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^weekdays?(?:\s+at\s+.+)?$").expect("valid regex"));
static RE_WEEKENDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^weekends?(?:\s+at\s+.+)?$").expect("valid regex"));
static RE_WEEKDAY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^(?:every|each|on)\s+{WEEKDAY_PATTERN}(?:\s+at\s+(.+))?$"
    ))
    .expect("valid regex")
});
static RE_MONTHLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:every\s+month|each\s+month|monthly)(?:\s+on\s+the\s+(\d{1,2})(?:st|nd|rd|th)?)?(?:\s+at\s+(.+))?$",
    )
    .expect("valid regex")
});
static RE_DAILY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:every\s+day|everyday|each\s+day|daily)(?:\s+at\s+(.+))?$")
        .expect("valid regex")
});
static RE_AT_TIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:every\s+day\s+)?at\s+(.+)$").expect("valid regex"));
static RE_TIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d{1,2})(?::(\d{2}))?\s*(am|pm)?$").expect("valid regex"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_through_valid_cron() {
        assert_eq!(translate("30 13 * * *").as_deref(), Some("30 13 * * *"));
    }

    #[test]
    fn translates_common_daily_phrases() {
        assert_eq!(
            translate("every day at 13:30").as_deref(),
            Some("30 13 * * *")
        );
        assert_eq!(
            translate("everyday at 13:30").as_deref(),
            Some("30 13 * * *")
        );
        assert_eq!(translate("daily").as_deref(), Some("0 0 * * *"));
        assert_eq!(translate("at noon").as_deref(), Some("0 12 * * *"));
        assert_eq!(
            translate("every day at 1:30 pm").as_deref(),
            Some("30 13 * * *")
        );
    }

    #[test]
    fn translates_intervals() {
        assert_eq!(translate("every minute").as_deref(), Some("* * * * *"));
        assert_eq!(
            translate("every 15 minutes").as_deref(),
            Some("*/15 * * * *")
        );
        assert_eq!(translate("hourly").as_deref(), Some("0 * * * *"));
        assert_eq!(translate("every 6 hours").as_deref(), Some("0 */6 * * *"));
    }

    #[test]
    fn translates_weekdays_and_weekends() {
        assert_eq!(
            translate("every monday at 09:00").as_deref(),
            Some("0 9 * * 1")
        );
        assert_eq!(
            translate("on friday at 17:30").as_deref(),
            Some("30 17 * * 5")
        );
        assert_eq!(
            translate("weekdays at 08:15").as_deref(),
            Some("15 8 * * 1-5")
        );
        assert_eq!(
            translate("weekends at 10:00").as_deref(),
            Some("0 10 * * 0,6")
        );
    }

    #[test]
    fn translates_monthly_phrases() {
        assert_eq!(
            translate("every month on the 1st at 02:00").as_deref(),
            Some("0 2 1 * *")
        );
        assert_eq!(translate("monthly").as_deref(), Some("0 0 1 * *"));
    }

    #[test]
    fn refuses_unknown_or_ambiguous_phrases() {
        assert_eq!(translate("whenever the moon is full"), None);
        assert_eq!(translate("every 0 minutes"), None);
        assert_eq!(translate("every 99 minutes"), None);
        assert_eq!(translate("every day at 25:00"), None);
        assert_eq!(translate(""), None);
    }

    #[test]
    fn extracts_an_expression_from_a_model_answer() {
        assert_eq!(
            extract_expression("30 13 * * *").as_deref(),
            Some("30 13 * * *")
        );
        assert_eq!(
            extract_expression("```\n30 13 * * *\n```").as_deref(),
            Some("30 13 * * *")
        );
        assert_eq!(
            extract_expression("cron: `30 13 * * *`").as_deref(),
            Some("30 13 * * *")
        );
        assert_eq!(extract_expression("none"), None);
        assert_eq!(extract_expression("I cannot do that."), None);
    }

    #[test]
    fn validates_field_ranges() {
        assert!(is_cron_expression("0 0 * * *"));
        assert!(is_cron_expression("*/15 0-6 1,15 * 1-5"));
        assert!(!is_cron_expression("60 0 * * *"));
        assert!(!is_cron_expression("0 24 * * *"));
        assert!(!is_cron_expression("0 0 0 * *"));
        assert!(!is_cron_expression("0 0 * * * *"));
        assert!(!is_cron_expression("not a cron"));
    }
}
