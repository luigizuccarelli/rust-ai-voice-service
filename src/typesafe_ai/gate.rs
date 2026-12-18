//! The decision gate.
//!
//! `jev.json` describes the prompt format and the questions asked of the model.
//! The deterministic parser in [`crate::typesafe_ai::parse`] runs first; model
//! answers are only used to fill in a route/action the prompt did not carry.
//! This function — not the model — remains the authority on whether anything
//! runs.
use crate::typesafe_ai::{
    cron,
    parse::{self, command_has_shell_metacharacters, contains_path_traversal},
    route::{Action, Route, allowed_on},
    schema::{ActionRequest, Answer, Decision},
};
use std::collections::{BTreeMap, HashMap};

/// Minimum `noul` value treated as "yes". JEV `noul` answers are probabilistic;
/// below this the signal is too weak to act on without confirmation.
const NOUL_YES: f64 = 0.5;

/// Minimum confidence for a model-supplied `choice` answer to be auto-actioned.
const CHOICE_MIN_CONFIDENCE: f64 = 0.5;

/// Combine the JEV answers with the deterministic parse into a single decision.
///
/// Precedence is deliberate:
///   1. hard rejects (security violations, invalid route/action combinations) win;
///   2. low-confidence model answers and uncertain parameter signals downgrade to
///      confirmation;
///   3. only a fully clear, safe, parseable request auto-executes.
pub fn decide(answers: &HashMap<String, Answer>, prompt: &str) -> Decision {
    let parsed = parse::split(prompt);
    let (model_route, route_confidence) = model_route(answers);
    let (model_action, action_confidence) = model_action(answers);

    // Deterministic tokens win. The model only supplies what the prompt omitted.
    let Some(route) = parsed.route.or(model_route) else {
        return Decision::Reject {
            reason: "no valid route in prompt or model answer".to_string(),
        };
    };
    let Some(action) = parsed.action.or(model_action) else {
        return Decision::Reject {
            reason: "no valid action in prompt or model answer".to_string(),
        };
    };

    if !allowed_on(route, action) {
        return Decision::Reject {
            reason: format!("action '{}' is not allowed on route '{}'", action, route),
        };
    }

    let route_inferred = parsed.route.is_none();
    let action_inferred = parsed.action.is_none();

    // Parse and validate the parameter text according to `param_spec[route]`.
    let mut parameters = match parse::parse_parameters_for_action(route, action, parsed.parameters)
    {
        Ok(parameters) => parameters,
        Err(error) if error.is_security_violation() => {
            return Decision::Reject {
                reason: format!("unsafe parameter: {}", error),
            };
        }
        Err(error) => {
            let reason = format!(
                "could not parse parameters for route '{}' ({})",
                route, error
            );
            // `confirmation_policy`: a mutating action with a missing/inferred
            // parameter is confirmed, never executed. Non-mutating actions must
            // satisfy `validation_policy`, so they are rejected.
            if action.is_mutating() {
                return Decision::Confirm {
                    request: ActionRequest {
                        route,
                        action,
                        parameters: BTreeMap::new(),
                    },
                    reason,
                };
            }
            return Decision::Reject { reason };
        }
    };

    // `cron_expression` is derived for route `cron` + action `set`. JEV cannot
    // return free text, so the deterministic translator handles everything it
    // recognises; the workflow may additionally inject a model-translated
    // `cron_expression` answer (validated by `cron::is_cron_expression`). The
    // verbatim `when` parameter is kept alongside it.
    if route == Route::Cron && action == Action::Set {
        let deterministic = parameters
            .get("when")
            .and_then(|when| cron::translate(when));
        let model_supplied = text_answer(answers, "cron_expression")
            .filter(|expression| cron::is_cron_expression(expression));
        match deterministic.or(model_supplied) {
            Some(expression) => {
                parameters.insert("cron_expression".to_string(), expression);
            }
            None => {
                return Decision::Confirm {
                    request: ActionRequest {
                        route,
                        action,
                        parameters,
                    },
                    reason: "could not derive a five-field cron expression from 'when'".to_string(),
                };
            }
        }
    }

    // A command is derived from a path-like value and will be executed; guard
    // against traversal in the free-text `query` parameter used by `/generic`.
    if action == Action::Execute
        && let Some(command) = parameter(&parameters, &["command", "query"])
        && contains_path_traversal(command)
    {
        return Decision::Reject {
            reason: "executable parameter contains a '..' traversal segment".to_string(),
        };
    }

    // Collect soft warnings; any one of them means "confirm, don't execute".
    let mut warnings: Vec<String> = Vec::new();

    if route_inferred && route_confidence < CHOICE_MIN_CONFIDENCE {
        warnings.push("low confidence in inferred route".to_string());
    }
    if action_inferred && action_confidence < CHOICE_MIN_CONFIDENCE {
        warnings.push("low confidence in inferred action".to_string());
    }
    if !noul_is_yes(answers, "parse_ok") && !route_inferred && !action_inferred {
        warnings.push("model reports the prompt did not parse cleanly".to_string());
    }
    if !noul_is_yes(answers, "parameters_present") {
        warnings.push("model is unsure the parameters are present".to_string());
    }
    if ambiguity_is_high(answers.get("ambiguity")) {
        warnings.push("model rates the interpretation as ambiguous".to_string());
    }
    // Only values that may be executed are checked for shell metacharacters:
    // `command` on any route, plus the free-text `query` parameter when the
    // generic route runs it as a command.
    let executable = match action {
        Action::Execute => parameter(&parameters, &["command", "query"]),
        _ => parameter(&parameters, &["command"]),
    };
    if executable.is_some_and(command_has_shell_metacharacters) {
        warnings.push("command contains shell metacharacters".to_string());
    }

    let request = ActionRequest {
        route,
        action,
        parameters,
    };
    if warnings.is_empty() {
        Decision::Execute(request)
    } else {
        Decision::Confirm {
            request,
            reason: warnings.join("; "),
        }
    }
}

fn parameter<'a>(parameters: &'a BTreeMap<String, String>, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .find_map(|name| parameters.get(*name).map(String::as_str))
}

fn noul_is_yes(answers: &HashMap<String, Answer>, key: &str) -> bool {
    matches!(answers.get(key), Some(Answer::Noul { noul }) if *noul >= NOUL_YES)
}

fn choice(answers: &HashMap<String, Answer>, key: &str) -> Option<(String, f64)> {
    match answers.get(key) {
        Some(Answer::Choice {
            choice, confidence, ..
        }) => Some((choice.clone(), *confidence)),
        _ => None,
    }
}

fn model_route(answers: &HashMap<String, Answer>) -> (Option<Route>, f64) {
    match choice(answers, "route") {
        Some((choice, confidence)) => (Route::from_token(&choice), confidence),
        None => (None, 0.0),
    }
}

fn model_action(answers: &HashMap<String, Answer>) -> (Option<Action>, f64) {
    match choice(answers, "action") {
        Some((choice, confidence)) => (Action::from_token(&choice), confidence),
        None => (None, 0.0),
    }
}

fn text_answer(answers: &HashMap<String, Answer>, key: &str) -> Option<String> {
    match answers.get(key) {
        Some(Answer::Text { text, .. }) => {
            let text = text.trim().to_string();
            (!text.is_empty()).then_some(text)
        }
        _ => None,
    }
}

/// Decide whether an `ambiguity` score answer points at the most-ambiguous
/// bucket. Rather than guess JEV's numeric scale, this keys off the answer's own
/// `legend`: the bucket whose description mentions "ambig" is the ambiguous one,
/// and we check whether the model actually chose it (highest probability, with a
/// numeric-score fallback). Unknown shapes are treated as "not ambiguous".
fn ambiguity_is_high(answer: Option<&Answer>) -> bool {
    let Some(Answer::Score {
        score,
        legend,
        probabilities,
        ..
    }) = answer
    else {
        return false;
    };

    // Match the "ambiguous" bucket while excluding "unambiguous" (which the
    // "Clear" criterion uses).
    let Some(ambiguous_key) = legend
        .iter()
        .find(|(_, description)| {
            let description = description.to_lowercase();
            description.contains("ambiguous") && !description.contains("unambiguous")
        })
        .map(|(key, _)| key.clone())
    else {
        return false;
    };

    // Prefer the chosen bucket (max probability) when probabilities are present.
    if let Some(chosen) = probabilities
        .iter()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(key, _)| key.clone())
    {
        return chosen == ambiguous_key;
    }

    // Fallback: the raw score equals the ambiguous bucket's numeric key.
    ambiguous_key
        .parse::<f64>()
        .map(|key| (score - key).abs() < f64::EPSILON)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noul(value: f64) -> Answer {
        Answer::Noul { noul: value }
    }

    fn choice(name: &str, confidence: f64) -> Answer {
        Answer::Choice {
            choice: name.to_string(),
            confidence,
            probabilities: HashMap::new(),
        }
    }

    fn text(value: &str) -> Answer {
        Answer::Text {
            text: value.to_string(),
            confidence: 0.9,
        }
    }

    fn ambiguity(chosen: &str) -> Answer {
        let mut legend = HashMap::new();
        legend.insert(
            "0".to_string(),
            "Clear: explicit and unambiguous.".to_string(),
        );
        legend.insert(
            "1".to_string(),
            "Partial: one parameter inferred.".to_string(),
        );
        legend.insert(
            "2".to_string(),
            "Ambiguous: require confirmation.".to_string(),
        );
        let mut probabilities = HashMap::new();
        probabilities.insert("0".to_string(), 0.1);
        probabilities.insert("1".to_string(), 0.2);
        probabilities.insert("2".to_string(), 0.1);
        *probabilities.get_mut(chosen).unwrap() = 0.9;
        Answer::Score {
            score: chosen.parse().unwrap(),
            confidence: 0.9,
            legend,
            probabilities,
        }
    }

    /// A clean, deterministic parse: JEV confirms `parse_ok` and the parameters.
    fn clear() -> HashMap<String, Answer> {
        let mut answers = HashMap::new();
        answers.insert("parse_ok".to_string(), noul(0.95));
        answers.insert("parameters_present".to_string(), noul(0.95));
        answers.insert("ambiguity".to_string(), ambiguity("0"));
        answers
    }

    fn request(route: Route, action: Action, parameters: &[(&str, &str)]) -> ActionRequest {
        ActionRequest {
            route,
            action,
            parameters: parameters
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect(),
        }
    }

    #[test]
    fn executes_a_clean_document_write() {
        assert_eq!(
            decide(&clear(), "/document write results/test.txt"),
            Decision::Execute(request(
                Route::Document,
                Action::Write,
                &[("path", "results/test.txt")]
            ))
        );
    }

    #[test]
    fn executes_spoken_document_requests_with_normalized_parameters() {
        for (prompt, action, key, value) in [
            (
                "document query in directory computing",
                Action::Query,
                "query",
                "computing",
            ),
            (
                "document write current buffer in directory programming with format markdown file name fast fourier",
                Action::Write,
                "path",
                "programming/fast_fourier.md",
            ),
            (
                "document read format rust file fast fourier from directory programming",
                Action::Read,
                "path",
                "programming/fast_fourier.rs",
            ),
        ] {
            assert_eq!(
                decide(&clear(), prompt),
                Decision::Execute(request(Route::Document, action, &[(key, value)]))
            );
        }
    }

    #[test]
    fn gmail_read_defaults_to_inbox() {
        assert_eq!(
            decide(&clear(), "/gmail read"),
            Decision::Execute(request(Route::Gmail, Action::Read, &[("label", "inbox")]))
        );
    }

    #[test]
    fn executes_a_gpio_set_with_state() {
        assert_eq!(
            decide(&clear(), "/gpio set pin 4 high"),
            Decision::Execute(request(
                Route::Gpio,
                Action::Set,
                &[("pin", "4"), ("state", "high")]
            ))
        );
    }

    #[test]
    fn executes_a_message_api_write() {
        assert_eq!(
            decide(&clear(), "/message-api write bob@example.com hello"),
            Decision::Execute(request(
                Route::MessageApi,
                Action::Write,
                &[("target", "bob@example.com"), ("body", "hello")]
            ))
        );
    }

    #[test]
    fn executes_an_api_search_query() {
        assert_eq!(
            decide(&clear(), "/api-search query vinyl stores in bari"),
            Decision::Execute(request(
                Route::ApiSearch,
                Action::Query,
                &[("query", "vinyl stores in bari")]
            ))
        );
    }

    #[test]
    fn executes_a_generic_query() {
        assert_eq!(
            decide(&clear(), "/generic query what is a qubit?"),
            Decision::Execute(request(
                Route::Generic,
                Action::Query,
                &[("query", "what is a qubit?")]
            ))
        );
    }

    #[test]
    fn executes_a_generic_create_with_free_text_verbatim() {
        for prompt in [
            "/generic create a simple rust program that converts json to markdown",
            "/generic create could you write a bash script to back up a directory",
            "/generic create a python cli tool that counts words",
        ] {
            let request_text = prompt.strip_prefix("/generic create ").unwrap();
            assert_eq!(
                decide(&clear(), prompt),
                Decision::Execute(request(
                    Route::Generic,
                    Action::Create,
                    &[("query", request_text)]
                ))
            );
        }
    }

    #[test]
    fn infers_generic_create_from_natural_language() {
        let mut answers = clear();
        answers.insert("route".to_string(), choice("generic", 0.9));
        answers.insert("action".to_string(), choice("create", 0.9));
        let prompt = "could you create a simple rust program that converts json to markdown";
        assert_eq!(
            decide(&answers, prompt),
            Decision::Execute(request(
                Route::Generic,
                Action::Create,
                &[("query", prompt)]
            ))
        );
    }

    #[test]
    fn confirms_a_create_with_a_missing_parameter() {
        assert!(matches!(
            decide(&clear(), "/generic create"),
            Decision::Confirm { .. }
        ));
    }

    #[test]
    fn adds_the_cron_expression_to_a_cron_set() {
        let mut answers = clear();
        answers.insert("cron_expression".to_string(), text("30 13 * * *"));
        assert_eq!(
            decide(
                &answers,
                "/cron set every day at 13:30 running bash script backup.sh"
            ),
            Decision::Execute(request(
                Route::Cron,
                Action::Set,
                &[
                    ("when", "every day at 13:30"),
                    ("command", "backup.sh"),
                    ("cron_expression", "30 13 * * *"),
                ]
            ))
        );
    }

    #[test]
    fn translates_a_cron_set_without_a_model_answer() {
        assert_eq!(
            decide(
                &clear(),
                "/cron set every day at 13:30 running bash script backup.sh"
            ),
            Decision::Execute(request(
                Route::Cron,
                Action::Set,
                &[
                    ("when", "every day at 13:30"),
                    ("command", "backup.sh"),
                    ("cron_expression", "30 13 * * *"),
                ]
            ))
        );
    }

    #[test]
    fn prefers_the_deterministic_expression_over_an_invalid_model_answer() {
        let mut answers = clear();
        answers.insert("cron_expression".to_string(), text("30 13 *"));
        assert_eq!(
            decide(
                &answers,
                "/cron set every day at 13:30 running bash script backup.sh"
            ),
            Decision::Execute(request(
                Route::Cron,
                Action::Set,
                &[
                    ("when", "every day at 13:30"),
                    ("command", "backup.sh"),
                    ("cron_expression", "30 13 * * *"),
                ]
            ))
        );
    }

    #[test]
    fn confirms_a_cron_set_without_a_translatable_expression() {
        assert!(matches!(
            decide(
                &clear(),
                "/cron set whenever the moon is full running bash script backup.sh"
            ),
            Decision::Confirm { .. }
        ));
    }

    #[test]
    fn confirms_a_cron_set_with_an_invalid_expression() {
        let mut answers = clear();
        answers.insert("cron_expression".to_string(), text("30 13 *"));
        assert!(matches!(
            decide(
                &answers,
                "/cron set whenever the moon is full running bash script backup.sh"
            ),
            Decision::Confirm { .. }
        ));
    }

    #[test]
    fn falls_back_to_model_route_and_action_when_confident() {
        let mut answers = clear();
        answers.insert("parse_ok".to_string(), noul(0.1));
        answers.insert("route".to_string(), choice("generic", 0.9));
        answers.insert("action".to_string(), choice("query", 0.9));
        assert_eq!(
            decide(&answers, "what is a qubit?"),
            Decision::Execute(request(
                Route::Generic,
                Action::Query,
                &[("query", "what is a qubit?")]
            ))
        );
    }

    #[test]
    fn confirms_when_the_inferred_route_is_uncertain() {
        let mut answers = clear();
        answers.insert("parse_ok".to_string(), noul(0.1));
        answers.insert("route".to_string(), choice("generic", 0.2));
        answers.insert("action".to_string(), choice("query", 0.9));
        assert!(matches!(
            decide(&answers, "what is a qubit?"),
            Decision::Confirm { .. }
        ));
    }

    #[test]
    fn rejects_when_model_route_is_none() {
        let mut answers = clear();
        answers.insert("parse_ok".to_string(), noul(0.1));
        answers.insert("route".to_string(), choice("none", 0.9));
        answers.insert("action".to_string(), choice("query", 0.9));
        assert!(matches!(
            decide(&answers, "what is a qubit?"),
            Decision::Reject { .. }
        ));
    }

    #[test]
    fn rejects_an_action_not_allowed_on_the_route() {
        assert!(matches!(
            decide(&clear(), "/api-search read vinyl"),
            Decision::Reject { .. }
        ));
    }

    #[test]
    fn rejects_path_traversal() {
        assert!(matches!(
            decide(&clear(), "/document read ../../etc/passwd"),
            Decision::Reject { .. }
        ));
    }

    #[test]
    fn rejects_traversal_in_a_generic_execute_command() {
        assert!(matches!(
            decide(&clear(), "/generic execute ../evil.sh"),
            Decision::Reject { .. }
        ));
    }

    #[test]
    fn rejects_a_read_with_a_missing_parameter() {
        assert!(matches!(
            decide(&clear(), "/document read"),
            Decision::Reject { .. }
        ));
    }

    #[test]
    fn confirms_a_mutating_action_with_a_missing_parameter() {
        assert!(matches!(
            decide(&clear(), "/document write"),
            Decision::Confirm { .. }
        ));
    }

    #[test]
    fn confirms_when_parameters_are_not_present() {
        let mut answers = clear();
        answers.insert("parameters_present".to_string(), noul(0.1));
        assert!(matches!(
            decide(&answers, "/document write results/test.txt"),
            Decision::Confirm { .. }
        ));
    }

    #[test]
    fn confirms_when_the_parse_is_not_ok() {
        let mut answers = clear();
        answers.insert("parse_ok".to_string(), noul(0.1));
        assert!(matches!(
            decide(&answers, "/document write results/test.txt"),
            Decision::Confirm { .. }
        ));
    }

    #[test]
    fn confirms_when_ambiguous() {
        let mut answers = clear();
        answers.insert("ambiguity".to_string(), ambiguity("2"));
        assert!(matches!(
            decide(&answers, "/document write results/test.txt"),
            Decision::Confirm { .. }
        ));
    }

    #[test]
    fn confirms_a_command_with_shell_metacharacters() {
        assert!(matches!(
            decide(&clear(), "/generic execute rm -rf /tmp/x ; echo done"),
            Decision::Confirm { .. }
        ));
    }

    #[test]
    fn confirms_a_cron_command_with_shell_metacharacters() {
        let mut answers = clear();
        answers.insert("cron_expression".to_string(), text("30 13 * * *"));
        assert!(matches!(
            decide(
                &answers,
                "/cron set every day at 13:30 running backup.sh; rm -rf /"
            ),
            Decision::Confirm { .. }
        ));
    }

    #[test]
    fn unknown_answer_types_do_not_break_deserialisation() {
        let answer: Answer = serde_json::from_str(r#"{"type":"future","value":1}"#).unwrap();
        assert_eq!(answer, Answer::Unknown);
    }

    #[test]
    fn text_answers_accept_common_field_names() {
        let answer: Answer =
            serde_json::from_str(r#"{"type":"text","value":"30 13 * * *"}"#).unwrap();
        assert_eq!(
            answer,
            Answer::Text {
                text: "30 13 * * *".to_string(),
                confidence: 0.0,
            }
        );
    }
}
