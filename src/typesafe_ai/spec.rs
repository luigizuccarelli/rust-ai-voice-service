//! Typed view of the JEV document.
//!
//! `jev.json` is the single source of truth for routes, actions, regex
//! parameter specifications, and the questions sent to JEV. It is embedded at
//! compile time so the parser can never drift from the payload the application
//! actually sends.
use crate::typesafe_ai::route::Route;
use regex::Regex;
use serde_derive::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::LazyLock;

/// The complete JEV document, compiled into the binary.
pub const JEV_JSON: &str = include_str!("../../config/jev.json");

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct JevSpec {
    pub model: String,
    pub version: u32,
    pub state: JevState,
    #[serde(default)]
    pub questions: HashMap<String, Question>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct JevState {
    pub prompt: String,
    pub input_format: String,
    pub call: String,
    pub routes: Vec<String>,
    pub actions: Vec<String>,
    pub route_actions: HashMap<String, Vec<String>>,
    pub action_semantics: HashMap<String, String>,
    pub param_spec: HashMap<String, ParamSpec>,
    pub regex_flags: String,
    pub parse_policy: String,
    pub validation_policy: String,
    pub confirmation_policy: String,
    pub extension: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ParamSpec {
    pub regex: String,
    #[serde(default)]
    pub required: Vec<String>,
    #[serde(default)]
    pub default: HashMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Question {
    #[serde(rename = "type")]
    pub kind: String,
    pub instructions: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_unless: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub criteria: Option<QuestionCriteria>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum QuestionCriteria {
    List(Vec<String>),
    Map(HashMap<String, String>),
}

static JEV: LazyLock<JevSpec> =
    LazyLock::new(|| serde_json::from_str(JEV_JSON).expect("embedded jev.json must be valid JSON"));

/// The parsed JEV document.
pub fn spec() -> &'static JevSpec {
    &JEV
}

static PARAM_REGEXES: LazyLock<HashMap<String, Regex>> = LazyLock::new(|| {
    let state = &spec().state;
    state
        .param_spec
        .iter()
        .map(|(route, param_spec)| {
            let pattern = with_flags(&param_spec.regex, &state.regex_flags);
            let regex = Regex::new(&pattern)
                .unwrap_or_else(|e| panic!("invalid param_spec regex for route '{route}': {e}"));
            (route.clone(), regex)
        })
        .collect()
});

/// The compiled `param_spec[route].regex`, with `regex_flags` applied.
pub fn param_regex(route: Route) -> Option<&'static Regex> {
    PARAM_REGEXES.get(route.as_str())
}

/// `state` fields that the System One request actually needs.
///
/// Everything else in `jev.json` is enforced in code (`call`, `regex_flags`,
/// `confirmation_policy`, `extension`) and only adds billable input tokens.
const WIRE_STATE_FIELDS: [&str; 8] = [
    "prompt",
    "input_format",
    "routes",
    "actions",
    "route_actions",
    "param_spec",
    "parse_policy",
    "validation_policy",
];

/// Build the JEV request payload with `{prompt}` replaced by `prompt`.
///
/// The document is parsed and re-serialized instead of doing a textual
/// replacement, so a prompt containing quotes, backslashes, or newlines cannot
/// corrupt the JSON request. Only the fields System One needs are sent:
///
/// * `version` is metadata for this application only; the request schema
///   accepts exactly `model`, `state`, `questions` and `assets`, and any extra
///   top-level field produces an opaque `400 api_usage_error`
///   "Invalid request.".
/// * `state` is reduced to [`WIRE_STATE_FIELDS`].
/// * `route` and `action` questions are only worth asking when the
///   deterministic parser did not resolve them from the prompt. Omitting the
///   resolved ones cuts roughly a third of the input tokens for a normal
///   prompt and cannot change the gate's decision, because it already prefers
///   the parsed tokens.
/// * `skip_unless` is a local hint that System One does not use.
pub fn payload_for(
    prompt: &str,
    ask_route: bool,
    ask_action: bool,
) -> Result<String, Box<dyn std::error::Error>> {
    let mut document: serde_json::Value = serde_json::from_str(JEV_JSON)?;
    if let Some(object) = document.as_object_mut() {
        object.remove("version");
    }

    let state = document
        .get_mut("state")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or_else(|| "jev.json is missing its 'state' object".to_string())?;
    state.retain(|key, _| WIRE_STATE_FIELDS.contains(&key.as_str()));
    state.insert(
        "prompt".to_string(),
        serde_json::Value::String(prompt.to_string()),
    );

    let questions = document
        .get_mut("questions")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or_else(|| "jev.json is missing its 'questions' object".to_string())?;
    // `skip_unless` is a local hint; System One has its own schema and does not
    // use it, so it is dead weight on the wire.
    for question in questions.values_mut() {
        if let Some(question) = question.as_object_mut() {
            question.remove("skip_unless");
        }
    }
    if !ask_route {
        questions.remove("route");
    }
    if !ask_action {
        questions.remove("action");
    }

    Ok(serde_json::to_string(&document)?)
}

fn with_flags(pattern: &str, flags: &str) -> String {
    let supported: String = flags
        .chars()
        .filter(|flag| matches!(flag, 'i' | 'm' | 's' | 'x' | 'U'))
        .collect();
    if supported.is_empty() {
        pattern.to_string()
    } else {
        format!("(?{}){}", supported, pattern)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_jev_deserialises() {
        let spec = spec();
        assert_eq!(spec.model, "jev-latest");
        assert_eq!(spec.version, 2);
        assert_eq!(spec.state.input_format, "<route> <action> <parameters>");
        assert_eq!(spec.state.call, "fn_execute(route, action, parameters)");
        assert!(spec.questions.contains_key("parse_ok"));
        assert!(spec.questions.contains_key("route"));
        assert!(spec.questions.contains_key("action"));
        assert!(spec.questions.contains_key("parameters_present"));
        assert!(spec.questions.contains_key("ambiguity"));
    }

    #[test]
    fn payload_injects_prompt_as_a_json_string() {
        let prompt = "say \"hi\" \\ and\nstop";
        let payload = payload_for(prompt, true, true).unwrap();
        let value: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(value["state"]["prompt"], prompt);
    }

    #[test]
    fn payload_omits_the_internal_version_field() {
        // System One rejects any top-level field besides model/state/questions/
        // assets with an opaque 400 api_usage_error.
        let payload = payload_for("test", true, true).unwrap();
        let value: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert!(value.get("version").is_none());
        assert_eq!(value["model"], "jev-latest");
        assert!(value["state"].is_object());
        assert!(value["questions"].is_object());
    }

    #[test]
    fn payload_sends_only_the_wire_state_fields() {
        let payload = payload_for("test", true, true).unwrap();
        let value: serde_json::Value = serde_json::from_str(&payload).unwrap();
        let state = value["state"].as_object().unwrap();
        let mut keys: Vec<&str> = state.keys().map(String::as_str).collect();
        keys.sort_unstable();
        let mut expected = WIRE_STATE_FIELDS.to_vec();
        expected.sort_unstable();
        assert_eq!(keys, expected);
        for omitted in [
            "call",
            "action_semantics",
            "regex_flags",
            "confirmation_policy",
            "extension",
        ] {
            assert!(
                !state.contains_key(omitted),
                "'{omitted}' should not be sent"
            );
        }
    }

    #[test]
    fn payload_omits_skip_unless_hints() {
        let payload = payload_for("test", true, true).unwrap();
        let value: serde_json::Value = serde_json::from_str(&payload).unwrap();
        for (name, question) in value["questions"].as_object().unwrap() {
            assert!(
                question.get("skip_unless").is_none(),
                "question '{name}' still carries skip_unless"
            );
        }
    }

    #[test]
    fn payload_can_omit_resolved_route_and_action_questions() {
        let all = payload_for("test", true, true).unwrap();
        let all: serde_json::Value = serde_json::from_str(&all).unwrap();
        assert!(all["questions"].get("route").is_some());
        assert!(all["questions"].get("action").is_some());

        let resolved = payload_for("test", false, false).unwrap();
        let resolved: serde_json::Value = serde_json::from_str(&resolved).unwrap();
        assert!(resolved["questions"].get("route").is_none());
        assert!(resolved["questions"].get("action").is_none());
        // Questions that still add information are always kept.
        assert!(resolved["questions"].get("parse_ok").is_some());
        assert!(resolved["questions"].get("parameters_present").is_some());
        assert!(resolved["questions"].get("ambiguity").is_some());
    }

    #[test]
    fn every_question_uses_a_system_one_supported_type() {
        // System One accepts noul, choice, score (and box on newer models only).
        for (name, question) in &spec().questions {
            assert!(
                matches!(question.kind.as_str(), "noul" | "choice" | "score"),
                "question '{name}' uses unsupported type '{}'",
                question.kind
            );
        }
    }

    #[test]
    fn every_route_has_a_spec_and_compiled_regex() {
        for route in Route::ALL {
            assert!(
                spec().state.param_spec.contains_key(route.as_str()),
                "missing param_spec for {}",
                route
            );
            assert!(
                param_regex(route).is_some(),
                "uncompiled regex for {}",
                route
            );
        }
    }

    #[test]
    fn regex_flags_are_applied() {
        let regex = param_regex(Route::Gmail).unwrap();
        assert!(regex.is_match("INBOX"));
    }
}
