use crate::typesafe_ai::route::{Action, Route};
use serde_derive::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fmt;

/// The response returned by the JEV inference endpoint.
#[derive(Deserialize, Debug, Clone, Default)]
pub struct TypeSafeAiResponse {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub answers: HashMap<String, Answer>,
    #[serde(default)]
    pub usage: Usage,
}

/// One answer produced for a question declared in `jev.json`.
///
/// `Unknown` keeps the client forward compatible: a new question type in
/// `jev.json` must not make the whole response fail to deserialize.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Answer {
    Noul {
        noul: f64,
    },
    Choice {
        choice: String,
        #[serde(default)]
        confidence: f64,
        #[serde(default)]
        probabilities: HashMap<String, f64>,
    },
    Score {
        score: f64,
        #[serde(default)]
        confidence: f64,
        #[serde(default)]
        legend: HashMap<String, String>,
        #[serde(default)]
        probabilities: HashMap<String, f64>,
    },
    Text {
        #[serde(alias = "value", alias = "answer", alias = "response")]
        text: String,
        #[serde(default)]
        confidence: f64,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize, Debug, Clone, Default)]
pub struct Usage {
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
}

/// Minimal inbound request body accepted by the HTTP endpoint.
// #[derive(Serialize, Deserialize, Debug, Clone)]
// pub struct PromptState {
//    pub prompt: String,
//}

/// Why parameter extraction failed. `NullByte`, `ControlCharacter`, and
/// `PathTraversal` are hard security failures; the rest are ordinary validation
/// failures that may be downgraded to confirmation by the gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// `param_spec[route]` is absent from `jev.json`.
    MissingParameterSpec(Route),
    /// The parameter text does not match `param_spec[route].regex`.
    ParameterMismatch { route: Route },
    /// A name in `param_spec[route].required` did not resolve to a value.
    MissingParameter(String),
    /// The extracted value was empty after trimming.
    Empty,
    /// The value exceeds the maximum accepted length.
    TooLong { len: usize, max: usize },
    /// The value contains a NUL byte (injection / truncation vector).
    NullByte,
    /// The value contains a control character (newline, etc.).
    ControlCharacter,
    /// The value contains a `..` segment (directory traversal).
    PathTraversal,
}

impl ParseError {
    /// Hard failures are security-relevant and must cause a hard reject rather
    /// than a confirmation prompt.
    pub fn is_security_violation(&self) -> bool {
        matches!(
            self,
            ParseError::NullByte | ParseError::ControlCharacter | ParseError::PathTraversal
        )
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::MissingParameterSpec(route) => {
                write!(f, "jev.json has no param_spec for route '{}'", route)
            }
            ParseError::ParameterMismatch { route } => {
                write!(
                    f,
                    "parameters do not match param_spec for route '{}'",
                    route
                )
            }
            ParseError::MissingParameter(name) => {
                write!(f, "required parameter '{}' is missing", name)
            }
            ParseError::Empty => write!(f, "extracted parameter is empty"),
            ParseError::TooLong { len, max } => {
                write!(f, "parameter too long ({} chars, max {})", len, max)
            }
            ParseError::NullByte => write!(f, "parameter contains a NUL byte"),
            ParseError::ControlCharacter => write!(f, "parameter contains a control character"),
            ParseError::PathTraversal => write!(f, "path contains a '..' traversal segment"),
        }
    }
}

impl std::error::Error for ParseError {}

/// A fully resolved request: a route, an action valid on that route, and the
/// named parameter map extracted according to `param_spec`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionRequest {
    pub route: Route,
    pub action: Action,
    pub parameters: BTreeMap<String, String>,
}

/// The final, code-owned decision about whether the classified action may run.
/// JEV answers and parsed parameters are combined by the gate into exactly one
/// of these outcomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Safe to execute automatically.
    Execute(ActionRequest),
    /// Plausible but not safe to auto-execute; route to human confirmation.
    Confirm {
        request: ActionRequest,
        reason: String,
    },
    /// Must not execute.
    Reject { reason: String },
}
