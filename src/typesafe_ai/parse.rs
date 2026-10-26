//! Deterministic prompt parsing.
//!
//! `jev.json` declares the prompt shape (`<route> <action> <parameters>`), the
//! known routes/actions, and a regex per route. This module applies that
//! specification in code so no model judgement is needed when all three parts
//! match. Model answers are only consulted by the gate when the deterministic
//! parse cannot complete.
use crate::typesafe_ai::{
    document,
    route::{Action, Route},
    schema::ParseError,
    spec::{param_regex, spec},
};
use std::collections::BTreeMap;

/// Upper bound on any accepted parameter value. Longer inputs are rejected
/// rather than truncated.
const MAX_LEN: usize = 4096;

/// Shell metacharacters that turn a single command into several, or redirect
/// I/O. Their presence never auto-executes; it forces human confirmation.
const SHELL_METACHARACTERS: &[&str] = &[
    ";", "&&", "||", "|", "`", "$(", "${", ">", "<", "&", "\n", "\r",
];

/// The three parts of the prompt split according to `state.input_format`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedPrompt<'a> {
    pub route: Option<Route>,
    pub action: Option<Action>,
    pub parameters: &'a str,
}

/// Split a prompt into `<route> <action> <parameters>`.
///
/// The format is strict, but the fallbacks keep partial prompts useful for the
/// gate: if only the route is present the model may still supply the action; if
/// only the action is present the model may still supply the route.
pub fn split(prompt: &str) -> ParsedPrompt<'_> {
    let (first, rest) = take_token(prompt);
    let Some(first) = first else {
        return ParsedPrompt {
            route: None,
            action: None,
            parameters: "",
        };
    };

    if let Some(route) = Route::from_token(first) {
        let (second, rest) = take_token(rest);
        let action = second.and_then(Action::from_token);
        // The input format is fixed: everything after the first two tokens is
        // the parameter text, even when the second token is not a valid action.
        let parameters = if second.is_some() { rest } else { "" };
        return ParsedPrompt {
            route: Some(route),
            action,
            parameters,
        };
    }

    if let Some(action) = Action::from_token(first) {
        return ParsedPrompt {
            route: None,
            action: Some(action),
            parameters: rest,
        };
    }

    ParsedPrompt {
        route: None,
        action: None,
        parameters: prompt.trim(),
    }
}

/// Parse `parameters` for `route` using `param_spec[route]`.
///
/// Named groups become the parameter map. `default` values fill any name that
/// did not resolve, and every name in `required` must be non-empty afterwards.
pub fn parse_parameters(
    route: Route,
    parameters: &str,
) -> Result<BTreeMap<String, String>, ParseError> {
    let param_spec = spec()
        .state
        .param_spec
        .get(route.as_str())
        .ok_or(ParseError::MissingParameterSpec(route))?;
    let regex = param_regex(route).ok_or(ParseError::MissingParameterSpec(route))?;

    let captures = regex
        .captures(parameters.trim())
        .ok_or(ParseError::ParameterMismatch { route })?;

    let mut values = BTreeMap::new();
    for name in regex.capture_names().flatten() {
        if let Some(value) = captures.name(name) {
            let value = value.as_str().trim();
            if !value.is_empty() {
                values.insert(name.to_string(), value.to_string());
            }
        }
    }

    for (name, value) in &param_spec.default {
        values.entry(name.clone()).or_insert_with(|| value.clone());
    }

    for name in &param_spec.required {
        if values.get(name).is_none_or(|value| value.is_empty()) {
            return Err(ParseError::MissingParameter(name.clone()));
        }
    }

    for (name, value) in &values {
        validate_value(name, value)?;
    }

    Ok(values)
}

/// Parse document phrases according to their action; other routes continue to
/// use the route-level `param_spec` from `jev.json`.
pub fn parse_parameters_for_action(
    route: Route,
    action: Action,
    parameters: &str,
) -> Result<BTreeMap<String, String>, ParseError> {
    if route != Route::Document {
        return parse_parameters(route, parameters);
    }
    // Check the original input as well as the normalized value. Otherwise a
    // phrase could hide traversal or control characters during normalization.
    validate_value("path", parameters)?;
    let values = document::normalize(action, parameters)?;
    for (name, value) in &values {
        validate_value(name, value)?;
    }
    Ok(values)
}

/// Does the command contain shell metacharacters that should block automatic
/// execution? This is a soft signal consumed by the decision gate, not a parse
/// error.
pub fn command_has_shell_metacharacters(command: &str) -> bool {
    SHELL_METACHARACTERS
        .iter()
        .any(|meta| command.contains(meta))
}

/// Does any whitespace-separated path-like token contain a `..` segment?
pub fn contains_path_traversal(value: &str) -> bool {
    value
        .split_whitespace()
        .any(|token| token.split(['/', '\\']).any(|segment| segment == ".."))
}

/// First token of the prompt, used only for diagnostics.
fn take_token(input: &str) -> (Option<&str>, &str) {
    let trimmed = input.trim_start();
    if trimmed.is_empty() {
        return (None, "");
    }
    match trimmed.split_once(char::is_whitespace) {
        Some((token, rest)) => (Some(token), rest.trim_start()),
        None => (Some(trimmed), ""),
    }
}

fn validate_value(name: &str, value: &str) -> Result<(), ParseError> {
    if value.is_empty() {
        return Err(ParseError::Empty);
    }
    if value.len() > MAX_LEN {
        return Err(ParseError::TooLong {
            len: value.len(),
            max: MAX_LEN,
        });
    }
    if value.contains('\0') {
        return Err(ParseError::NullByte);
    }
    if value.chars().any(char::is_control) {
        return Err(ParseError::ControlCharacter);
    }
    // Names that resolve to filesystem-like values must not escape their root.
    if matches!(name, "path" | "command" | "target") && contains_path_traversal(value) {
        return Err(ParseError::PathTraversal);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_route_action_and_parameters() {
        let parsed = split("/document write results/test.txt");
        assert_eq!(parsed.route, Some(Route::Document));
        assert_eq!(parsed.action, Some(Action::Write));
        assert_eq!(parsed.parameters, "results/test.txt");
    }

    #[test]
    fn accepts_route_without_leading_slash() {
        let parsed = split("api-search query vinyl stores");
        assert_eq!(parsed.route, Some(Route::ApiSearch));
        assert_eq!(parsed.action, Some(Action::Query));
        assert_eq!(parsed.parameters, "vinyl stores");
    }

    #[test]
    fn route_and_action_are_case_insensitive() {
        let parsed = split("GMAIL READ INBOX");
        assert_eq!(parsed.route, Some(Route::Gmail));
        assert_eq!(parsed.action, Some(Action::Read));
        assert_eq!(parsed.parameters, "INBOX");
    }

    #[test]
    fn action_only_prompt_keeps_remaining_parameters() {
        let parsed = split("query what is a qubit?");
        assert_eq!(parsed.route, None);
        assert_eq!(parsed.action, Some(Action::Query));
        assert_eq!(parsed.parameters, "what is a qubit?");
    }

    #[test]
    fn unparsable_prompt_keeps_whole_text_as_parameters() {
        let parsed = split("what is a qubit?");
        assert_eq!(parsed.route, None);
        assert_eq!(parsed.action, None);
        assert_eq!(parsed.parameters, "what is a qubit?");
    }

    #[test]
    fn split_and_parameters_form_a_full_request() {
        let parsed = split("/document write results/test.txt");
        assert_eq!(parsed.route, Some(Route::Document));
        assert_eq!(parsed.action, Some(Action::Write));
        assert_eq!(
            parse_parameters(Route::Document, parsed.parameters),
            Ok(BTreeMap::from([(
                "path".to_string(),
                "results/test.txt".to_string()
            )]))
        );
    }

    #[test]
    fn normalizes_spoken_document_requests() {
        for (prompt, expected_key, expected_value) in [
            (
                "document query in directory computing",
                "query",
                "computing",
            ),
            (
                "document write current buffer in directory programming with format markdown file name fast fourier",
                "path",
                "programming/fast_fourier.md",
            ),
            (
                "document read format rust file fast fourier from directory programming",
                "path",
                "programming/fast_fourier.rs",
            ),
            (
                "document read format text file daily notes from directory docs",
                "path",
                "docs/daily_notes.txt",
            ),
            (
                "document write current buffer in directory data with format json file name example",
                "path",
                "data/example.json",
            ),
        ] {
            let parsed = split(prompt);
            let values = parse_parameters_for_action(
                parsed.route.unwrap(),
                parsed.action.unwrap(),
                parsed.parameters,
            )
            .unwrap();
            assert_eq!(
                values.get(expected_key).map(String::as_str),
                Some(expected_value),
                "{prompt}"
            );
        }
    }

    #[test]
    fn document_rejects_invalid_or_unsafe_spoken_paths() {
        for text in [
            "current buffer in directory ../private with format markdown file name notes",
            "current buffer in directory docs with format markdown file name ../secrets",
        ] {
            assert_eq!(
                parse_parameters_for_action(Route::Document, Action::Write, text),
                Err(ParseError::PathTraversal)
            );
        }
        assert!(
            parse_parameters_for_action(
                Route::Document,
                Action::Write,
                "current buffer in directory docs with format unknown file name notes"
            )
            .is_err()
        );
        assert_eq!(
            parse_parameters_for_action(Route::Document, Action::Read, "docs/notes.md")
                .unwrap()
                .get("path")
                .map(String::as_str),
            Some("docs/notes.md")
        );
    }

    #[test]
    fn gmail_defaults_to_inbox_when_no_label_is_named() {
        let parameters = parse_parameters(Route::Gmail, "").unwrap();
        assert_eq!(parameters.get("label").map(String::as_str), Some("inbox"));
    }

    #[test]
    fn gmail_resolves_named_label() {
        let parameters = parse_parameters(Route::Gmail, "updates").unwrap();
        assert_eq!(parameters.get("label").map(String::as_str), Some("updates"));
    }

    #[test]
    fn gpio_captures_optional_state() {
        let parameters = parse_parameters(Route::Gpio, "pin 4 high").unwrap();
        assert_eq!(parameters.get("pin").map(String::as_str), Some("4"));
        assert_eq!(parameters.get("state").map(String::as_str), Some("high"));
    }

    #[test]
    fn gpio_state_is_optional() {
        let parameters = parse_parameters(Route::Gpio, "GPIO 17").unwrap();
        assert_eq!(parameters.get("pin").map(String::as_str), Some("17"));
        assert!(!parameters.contains_key("state"));
    }

    #[test]
    fn message_api_captures_optional_body() {
        let parameters =
            parse_parameters(Route::MessageApi, "bob@example.com hello there").unwrap();
        assert_eq!(
            parameters.get("target").map(String::as_str),
            Some("bob@example.com")
        );
        assert_eq!(
            parameters.get("body").map(String::as_str),
            Some("hello there")
        );
    }

    #[test]
    fn cron_captures_when_and_command() {
        let parameters = parse_parameters(
            Route::Cron,
            "every day at 13:30 running bash script backup.sh",
        )
        .unwrap();
        assert_eq!(
            parameters.get("when").map(String::as_str),
            Some("every day at 13:30")
        );
        assert_eq!(
            parameters.get("command").map(String::as_str),
            Some("backup.sh")
        );
    }

    #[test]
    fn api_search_copies_query_verbatim() {
        let parameters =
            parse_parameters(Route::ApiSearch, "all vinyl stores in bari italy").unwrap();
        assert_eq!(
            parameters.get("query").map(String::as_str),
            Some("all vinyl stores in bari italy")
        );
    }

    #[test]
    fn api_search_read_is_not_allowed() {
        use crate::typesafe_ai::route::allowed_on;

        let parsed = split("api-search read vinyl");
        assert_eq!(parsed.route, Some(Route::ApiSearch));
        assert_eq!(parsed.action, Some(Action::Read));
        assert!(!allowed_on(Route::ApiSearch, Action::Read));
    }

    #[test]
    fn missing_required_parameter_is_rejected() {
        assert_eq!(
            parse_parameters(Route::Document, ""),
            Err(ParseError::ParameterMismatch {
                route: Route::Document
            })
        );
    }

    #[test]
    fn path_traversal_is_rejected() {
        assert_eq!(
            parse_parameters(Route::Document, "../../etc/passwd"),
            Err(ParseError::PathTraversal)
        );
        assert_eq!(
            parse_parameters(Route::Cron, "daily running ../../etc/evil.sh"),
            Err(ParseError::PathTraversal)
        );
    }

    #[test]
    fn null_byte_is_rejected() {
        assert_eq!(
            parse_parameters(Route::Generic, "hello\0world"),
            Err(ParseError::NullByte)
        );
    }

    #[test]
    fn overlong_value_is_rejected() {
        let long = "a".repeat(MAX_LEN + 1);
        assert!(matches!(
            parse_parameters(Route::Generic, &long),
            Err(ParseError::TooLong { .. })
        ));
    }

    #[test]
    fn detects_shell_metacharacters() {
        assert!(command_has_shell_metacharacters("rm -rf / ; echo done"));
        assert!(command_has_shell_metacharacters("cat f | grep x"));
        assert!(command_has_shell_metacharacters("echo $(whoami)"));
        assert!(!command_has_shell_metacharacters("./build.sh --release"));
    }

    #[test]
    fn security_violations_are_classified() {
        assert!(ParseError::PathTraversal.is_security_violation());
        assert!(ParseError::NullByte.is_security_violation());
        assert!(ParseError::ControlCharacter.is_security_violation());
        assert!(
            !ParseError::ParameterMismatch {
                route: Route::Document
            }
            .is_security_violation()
        );
    }
}
