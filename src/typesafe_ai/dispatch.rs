//! Route-aware execution.
//!
//! Every gated request is dispatched through one entry point,
//! [`fn_execute(route, action, parameters)`](fn_execute), matching
//! `state.call` in `jev.json`. The route selects the subsystem, the action
//! selects the operation, and the parameter map carries the values extracted by
//! `param_spec[route]`.
use crate::clients::{
    generic::{GenericClient, GenericClientInterface},
    gmail::fetch_recent,
    llm::{LlmInterfaceOpenApi, LlmOpenApi},
    serpapi::{SerpApi, SerpApiInterface},
};
use crate::config::load::ConfigParameters;
use crate::typesafe_ai::{
    cron,
    route::{Action, Route, allowed_on},
};
use std::collections::BTreeMap;

pub trait FunctionCallIntefrace {
    fn new(config: ConfigParameters) -> Self;
    async fn execute(
        &self,
        route: Route,
        action: Action,
        parameters: &BTreeMap<String, String>,
    ) -> Result<String, Box<dyn std::error::Error>>;
}

pub struct FunctionCall {
    config: ConfigParameters,
}

impl FunctionCallIntefrace for FunctionCall {
    fn new(config: ConfigParameters) -> Self {
        FunctionCall { config }
    }

    /// Dispatch a gated request to its route-aware subsystem.
    async fn execute(
        &self,
        route: Route,
        action: Action,
        parameters: &BTreeMap<String, String>,
    ) -> Result<String, Box<dyn std::error::Error>> {
        if !allowed_on(route, action) {
            return Ok(format!(
                "action '{}' is not allowed on route '{}'",
                action, route
            ));
        }
        if let Some(name) = missing_parameter(route, action, parameters) {
            return Ok(format!("missing required parameter '{}'", name));
        }

        let response = match route {
            Route::ApiSearch => {
                let query = parameters.get("query").cloned().unwrap_or_default();
                SerpApi::search(
                    self.config.serpapi_url.clone(),
                    self.config.serpapi_engine.clone(),
                    self.config.serpapi_token.clone(),
                    query,
                )
                .await?
            }
            Route::Cron => schedule_cron(action, parameters)?,
            Route::Document => {
                let url = self.config.document_server_url.clone();
                GenericClient::run(url, document_payload(action, parameters)).await?
            }
            Route::Generic => match action {
                Action::Query => {
                    let query = parameters.get("query").cloned().unwrap_or_default();
                    let url = self.config.llm_url.clone();
                    let token = self.config.llm_token.clone();
                    let model = self.config.llm_model.clone();
                    let save = self.config.save_to_tmp.clone();
                    LlmOpenApi::run(query, url, token, model, save).await?
                }
                Action::Create => {
                    let query = parameters.get("query").cloned().unwrap_or_default();
                    let url = self.config.llm_url.clone();
                    let token = self.config.llm_token.clone();
                    let model = self.config.llm_model.clone();
                    let save = self.config.save_to_tmp.clone();
                    LlmOpenApi::run(create_program_prompt(&query), url, token, model, save).await?
                }
                Action::Execute => temp_stub(route, action, parameters),
                _ => "action not allowed".to_string(),
            },
            Route::Gmail => match action {
                Action::Read => {
                    fetch_recent(&self.config.gmail_user, &self.config.gmail_token, 10)?
                }
                _ => "action not allowed".to_string(),
            },
            Route::Gpio | Route::MessageApi => temp_stub(route, action, parameters),
        };
        Ok(response)
    }
}

/// The document service receives the normalized command, not the spoken
/// modifiers used to derive its path or search term.
fn document_payload(action: Action, parameters: &BTreeMap<String, String>) -> String {
    let value = if action == Action::Query {
        parameters.get("query")
    } else {
        parameters.get("path")
    }
    .map(String::as_str)
    .unwrap_or_default();
    format!("document {action} {value}")
}

/// Build the LLM instruction for `generic`/`create`. The request itself
/// determines the language (Rust, Bash, Python, or any other); no language is
/// assumed here.
fn create_program_prompt(request: &str) -> String {
    format!(
        "Create a complete, self-contained program or script for the request below. \
         Use the programming language requested in the request (for example Rust, Bash, \
         Python, or any other language); do not default to a different language. \
         Return only the complete source code with no extra explanation.\n<<<{request}>>>"
    )
}

/// The parameter a route/action pair cannot run without. Route-specific
/// defaults (e.g. the Gmail `label` default of `inbox`) are already applied by
/// the parser and are therefore not required here.
fn missing_parameter(
    route: Route,
    action: Action,
    parameters: &BTreeMap<String, String>,
) -> Option<&'static str> {
    let required = match (route, action) {
        (Route::ApiSearch, _) | (Route::Generic, Action::Query | Action::Create) => "query",
        (Route::Document, Action::Query) => "query",
        (Route::Document, _) => "path",
        (Route::Gpio, _) => "pin",
        (Route::MessageApi, _) => "target",
        (Route::Cron, Action::Set | Action::Update | Action::Execute) => "command",
        _ => return None,
    };
    parameters
        .get(required)
        .is_none_or(|value| value.is_empty())
        .then_some(required)
}

/// `cron` — register or inspect a schedule. `cron_expression` is set by the
/// gate from the deterministic translator (or a validated LLM fallback); the
/// verbatim `when` field remains the fallback.
fn schedule_cron(
    action: Action,
    parameters: &BTreeMap<String, String>,
) -> Result<String, Box<dyn std::error::Error>> {
    let schedule = parameters
        .get("cron_expression")
        .cloned()
        .or_else(|| {
            parameters
                .get("when")
                .and_then(|when| cron::translate(when))
        })
        .or_else(|| parameters.get("when").cloned())
        .unwrap_or_default();
    let command = parameters
        .get("command")
        .map(String::as_str)
        .unwrap_or_default();

    let result = match action {
        Action::Set | Action::Update => {
            format!("{} executing {}", schedule, command)
        }
        Action::Read => "cron schedule lookup is not implemented".to_string(),
        Action::Execute => format!("executing {}", command),
        _ => "action not allowed".to_string(),
    };
    Ok(format!("cron scheduled {}", result))
}

// delete once tested
fn temp_stub(route: Route, action: Action, parameters: &BTreeMap<String, String>) -> String {
    format!(
        "route : {:?} , action: {} , parameters: {:?}",
        route, action, parameters
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_query_requires_query_not_path() {
        let query = BTreeMap::from([("query".into(), "computing".into())]);
        assert_eq!(
            missing_parameter(Route::Document, Action::Query, &query),
            None
        );
        assert_eq!(
            missing_parameter(Route::Document, Action::Read, &query),
            Some("path")
        );
    }

    #[test]
    fn generic_create_requires_the_free_text_request() {
        let query = BTreeMap::from([("query".into(), "create a rust program".into())]);
        assert_eq!(
            missing_parameter(Route::Generic, Action::Create, &query),
            None
        );
        assert_eq!(
            missing_parameter(Route::Generic, Action::Create, &BTreeMap::new()),
            Some("query")
        );
    }

    #[test]
    fn create_program_prompt_is_language_agnostic() {
        let request = "could you create a simple rust program that converts json to markdown";
        let prompt = create_program_prompt(request);
        assert!(prompt.contains(request));
        assert!(prompt.contains("Rust, Bash"));
        assert!(prompt.contains("any other language"));
    }

    #[test]
    fn document_payload_uses_normalized_action_and_value() {
        for (action, key, value, expected) in [
            (
                Action::Query,
                "query",
                "computing",
                "document query computing",
            ),
            (
                Action::Write,
                "path",
                "programming/fast_fourier.md",
                "document write programming/fast_fourier.md",
            ),
            (
                Action::Read,
                "path",
                "programming/fast_fourier.rs",
                "document read programming/fast_fourier.rs",
            ),
        ] {
            let parameters = BTreeMap::from([(key.into(), value.into())]);
            assert_eq!(document_payload(action, &parameters), expected);
        }
    }
}
