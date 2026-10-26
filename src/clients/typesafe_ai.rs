use crate::clients::pretty_json;
use crate::typesafe_ai::spec;
use custom_logger as log;
use hyper::StatusCode;
use reqwest::Client;
use std::time::Duration;
use std::time::Instant;

// typesafe-ai api call

pub trait TypeSafeAiInterface {
    async fn execute(
        payload: String,
        url: String,
        token: String,
    ) -> Result<String, Box<dyn std::error::Error>>;

    /// Build the JEV request payload from the embedded `jev.json`.
    ///
    /// `ask_route`/`ask_action` should be `false` when the deterministic parser
    /// already resolved that token, so the redundant question is not billed.
    fn get_typesafe_ai_json(
        prompt: &str,
        ask_route: bool,
        ask_action: bool,
    ) -> Result<String, Box<dyn std::error::Error>>;
}

pub struct TypeSafeAi {}

impl TypeSafeAiInterface for TypeSafeAi {
    async fn execute(
        payload: String,
        url: String,
        token: String,
    ) -> Result<String, Box<dyn std::error::Error>> {
        log::debug!("[execute] typesafe-ai inference endpoint");
        log::debug!("[execute] typesafe-ai url {}", url);
        log::debug!("[execute] typesafe-ai payload len {}", payload.len());
        log::trace!("[execute] typesafe-ai {}", payload);

        let start = Instant::now();
        let client_res = Client::builder()
            .danger_accept_invalid_certs(true)
            .http1_title_case_headers()
            .timeout(Duration::new(1200, 0))
            .build();

        let client = match client_res {
            Ok(client) => {
                log::debug!("[execute] typesafe-ai client created");
                client
            }
            Err(e) => {
                return Err(Box::from(format!("[execute] typesafe-ai  {} ", e)));
            }
        };

        let client_res = client
            .post(url)
            .bearer_auth(token.trim())
            .header("Content-Type", "application/json")
            .body(payload)
            .send()
            .await;

        let response = match client_res {
            Ok(result) => {
                let status = result.status();
                log::debug!("[execute] typesafe-ai response status {}", status);
                match status {
                    StatusCode::OK => {
                        let contents = result.bytes().await?;
                        let body = String::from_utf8(contents.to_vec())?;
                        let result = pretty_json(&body);
                        log::debug!("[execute] response {}", result);
                        result
                    }
                    _ => {
                        let contents = result.bytes().await?;
                        let body = String::from_utf8(contents.to_vec())
                            .unwrap_or_else(|_| "could not parse error".to_string());
                        return Err(Box::from(describe_error(status, &body)));
                    }
                }
            }
            Err(e) => {
                return Err(Box::from(format!("[execute] typesafe-ai error {}", e)));
            }
        };

        let elapsed = start.elapsed();
        log::info!(
            "[execute] typesafe-ai api call completed task in {:?}",
            elapsed
        );
        Ok(response)
    }

    fn get_typesafe_ai_json(
        prompt: &str,
        ask_route: bool,
        ask_action: bool,
    ) -> Result<String, Box<dyn std::error::Error>> {
        spec::payload_for(prompt, ask_route, ask_action)
    }
}

/// Turn a TypeSafe error body into a readable message.
///
/// `400 api_usage_error` bodies are an object, 422 bodies are a list of field
/// errors and 404 bodies are a plain string. Keeping the status and the
/// `error_type` in the message makes an opaque "Invalid request." traceable.
fn describe_error(status: StatusCode, body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body)
        && let Some(detail) = value.get("detail")
    {
        if let Some(error_type) = detail.get("error_type").and_then(|value| value.as_str()) {
            let message = detail
                .get("message")
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            return format!(
                "[execute] typesafe-ai HTTP {} {}: {}",
                status.as_u16(),
                error_type,
                message
            );
        }
        return format!(
            "[execute] typesafe-ai HTTP {} detail: {}",
            status.as_u16(),
            detail
        );
    }
    format!(
        "[execute] typesafe-ai HTTP {}: {}",
        status.as_u16(),
        body.trim()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_api_usage_errors() {
        let body = r#"{"detail":{"error_type":"api_usage_error","message":"Invalid request."}}"#;
        assert_eq!(
            describe_error(StatusCode::BAD_REQUEST, body),
            "[execute] typesafe-ai HTTP 400 api_usage_error: Invalid request."
        );
    }

    #[test]
    fn describes_validation_errors() {
        let body =
            r#"{"detail":[{"loc":["body","state"],"msg":"Field required","type":"missing"}]}"#;
        let message = describe_error(StatusCode::UNPROCESSABLE_ENTITY, body);
        assert!(message.contains("HTTP 422 detail:"));
        assert!(message.contains("Field required"));
    }

    #[test]
    fn describes_plain_text_errors() {
        assert_eq!(
            describe_error(StatusCode::INTERNAL_SERVER_ERROR, "boom\n"),
            "[execute] typesafe-ai HTTP 500: boom"
        );
    }
}
