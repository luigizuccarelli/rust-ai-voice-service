use crate::CURRENT_BUFFER;
use chrono::Local;
use custom_logger as log;
use hyper::StatusCode;
use reqwest::Client;
use serde_derive::Deserialize;
use serde_derive::Serialize;
use serde_json::Value;
use std::fs;
use std::time::Duration;
use std::time::Instant;

// openapi schema

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenaiChatCompletions {
    pub id: String,
    pub object: String,
    pub created: i64,
    pub model: String,
    pub choices: Vec<Choice>,
    pub usage: Usage,
    #[serde(rename = "service_tier")]
    pub service_tier: Option<String>,
    #[serde(rename = "system_fingerprint")]
    pub system_fingerprint: Value,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub index: i64,
    pub message: Message,
    #[serde(rename = "finish_reason")]
    pub finish_reason: String,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub role: String,
    pub content: String,
    pub refusal: Option<Value>,
    pub annotations: Option<Vec<Value>>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    #[serde(rename = "prompt_tokens")]
    pub prompt_tokens: i64,
    #[serde(rename = "completion_tokens")]
    pub completion_tokens: i64,
    #[serde(rename = "total_tokens")]
    pub total_tokens: i64,
    #[serde(rename = "prompt_tokens_details")]
    pub prompt_tokens_details: PromptTokensDetails,
    #[serde(rename = "completion_tokens_details")]
    pub completion_tokens_details: CompletionTokensDetails,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptTokensDetails {
    #[serde(rename = "cached_tokens")]
    pub cached_tokens: i64,
    #[serde(rename = "audio_tokens")]
    pub audio_tokens: Option<i64>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionTokensDetails {
    #[serde(rename = "reasoning_tokens")]
    pub reasoning_tokens: i64,
    #[serde(rename = "audio_tokens")]
    pub audio_tokens: Option<i64>,
    #[serde(rename = "accepted_prediction_tokens")]
    pub accepted_prediction_tokens: i64,
    #[serde(rename = "rejected_prediction_tokens")]
    pub rejected_prediction_tokens: i64,
}

#[allow(unused)]
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestSchema {
    pub model: String,
    pub messages: Vec<RequestMessage>,
    pub temperature: f64,
    pub top_p: f64,
    pub stream: bool,
    pub max_tokens: i32,
}

#[allow(unused)]
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestMessage {
    pub role: String,
    pub content: String,
}

pub trait LlmInterfaceOpenApi {
    async fn run(
        prompt: String,
        url: String,
        token: String,
        model: String,
        save_to_tmp: bool,
    ) -> Result<String, Box<dyn std::error::Error>>;
}

pub struct LlmOpenApi {}

impl LlmInterfaceOpenApi for LlmOpenApi {
    async fn run(
        prompt: String,
        url: String,
        token: String,
        model: String,
        save_to_tmp: bool,
    ) -> Result<String, Box<dyn std::error::Error>> {
        log::debug!("[run] executing llm openapi inference endpoint");
        log::debug!("[run] executing llm openapi url {}", url);
        log::debug!("[run] executing llm openapi model {}", model);
        log::debug!("[run] executing llm openapi prompt len {}", prompt.len());

        let start = Instant::now();

        let system_msg = RequestMessage {
            role: "system".to_string(),
            content: "you are a helpfull ai assistant, pay attention to the user's specfic formatting requests".to_string(),
        };
        let user_msg = RequestMessage {
            role: "user".to_owned(),
            content: prompt,
        };
        let vec_msgs = vec![system_msg, user_msg];
        let rs = RequestSchema {
            model,
            temperature: 0.1,
            stream: false,
            max_tokens: 32000,
            top_p: 0.9,
            messages: vec_msgs,
        };
        let json_request = serde_json::to_string(&rs)?;
        log::trace!("[run] openapi json payload {}", json_request);

        let client_res = Client::builder()
            .danger_accept_invalid_certs(true)
            .http1_title_case_headers()
            .timeout(Duration::new(1200, 0))
            .build();

        let client = match client_res {
            Ok(client) => {
                log::debug!("[run] llm openapi client created");
                client
            }
            Err(e) => {
                return Err(Box::from(format!("[run] llm openapi {} ", e)));
            }
        };

        let client_res = client
            .post(url)
            .bearer_auth(token.trim())
            .header("Content-Type", "application/json")
            .body(json_request)
            .send()
            .await;

        let response = match client_res {
            Ok(result) => {
                let status = result.status();
                log::debug!("[run] llm openapi response status {}", status);
                match status {
                    StatusCode::OK => {
                        let contents = result.bytes().await?;
                        let chat_response: OpenaiChatCompletions =
                            serde_json::from_slice(&contents)?;
                        chat_response.choices[0].message.content.clone()
                    }
                    _ => {
                        let contents = result.bytes().await?;
                        return Err(Box::from(format!(
                            "[run] llm openapi {}",
                            String::from_utf8(contents.to_vec())
                                .unwrap_or("could not parse error".to_string())
                        )));
                    }
                }
            }
            Err(e) => {
                return Err(Box::from(format!("[run] llm openapi error {}", e)));
            }
        };
        let elapsed = start.elapsed();
        let msg = format!("[run] llm client completed successfully in {:?}", elapsed);
        log::info!("[run] {}", msg);
        println!("{}", response);
        *CURRENT_BUFFER.lock()? = response.clone();
        if save_to_tmp {
            let date = Local::now();
            let file_dir = format!("/tmp/{}-response.txt", date.format("%Y%m%d%H%M%S"));
            fs::write(file_dir.clone(), response)?;
            log::info!("[run] llm save_to_tmp set, saved to {}", file_dir);
        }
        Ok(msg)
    }
}
