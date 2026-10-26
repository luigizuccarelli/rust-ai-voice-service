use crate::CURRENT_BUFFER;
use custom_logger as log;
use hyper::StatusCode;
use reqwest::Client;
use serde_derive::Deserialize;
use serde_derive::Serialize;
use std::collections::HashMap;
use std::time::Duration;
use std::time::Instant;
use urlencoding::encode;

// for more details on serpapi refer to this link
// https://serpapi.com/search-engine-apis

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(unused)]
pub struct SearchResults {
    #[serde(rename = "organic_results")]
    pub organic_results: Vec<OrganicResult>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganicResult {
    pub position: i64,
    pub title: String,
    pub link: String,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(unused)]
pub struct AboutThisResult {
    pub source: Source,
    pub languages: Vec<String>,
    pub regions: Vec<String>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub description: String,
    #[serde(rename = "source_info_link")]
    pub source_info_link: String,
    pub icon: String,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(unused)]
pub struct AiResult {
    #[serde(rename = "ai_overview")]
    pub ai_overview: AiOverview,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiOverview {
    #[serde(rename = "text_blocks")]
    pub text_blocks: Vec<TextBlock>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextBlock {
    #[serde(rename = "type")]
    pub type_field: String,
    pub snippet: Option<String>,
    #[serde(rename = "snippet_links")]
    #[serde(default)]
    pub snippet_links: Vec<SnippetLink>,
    #[serde(rename = "snippet_highlighted_words")]
    #[serde(default)]
    pub snippet_highlighted_words: Vec<String>,
    #[serde(rename = "reference_indexes")]
    #[serde(default)]
    pub reference_indexes: Vec<i64>,
    #[serde(default)]
    pub list: Vec<List>,
    pub video: Option<Video>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnippetLink {
    pub link: String,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct List {
    pub snippet: String,
    #[serde(rename = "snippet_links")]
    #[serde(default)]
    pub snippet_links: Vec<SnippetLink>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Video {
    pub link: String,
    pub thumbnail: String,
}

pub trait SerpApiInterface {
    async fn search(
        url: String,
        engine: String,
        api_key: String,
        query: String,
    ) -> Result<String, Box<dyn std::error::Error>>;
}

pub struct SerpApi {}

impl SerpApiInterface for SerpApi {
    async fn search(
        url: String,
        engine: String,
        api_key: String,
        query: String,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let start = Instant::now();
        let mut setting = HashMap::new();

        setting.insert("q".to_string(), encode(&query).to_string());
        setting.insert("api_key".to_string(), api_key);
        setting.insert("engine".to_string(), engine.clone());
        setting.insert("source".to_string(), "rust-iot-claw".to_string());

        let client_res = Client::builder()
            .danger_accept_invalid_certs(true)
            .http1_title_case_headers()
            .timeout(Duration::new(1200, 0))
            .build();

        let client = match client_res {
            Ok(client) => {
                log::debug!("[search] serpapi client created");
                client
            }
            Err(e) => {
                return Err(Box::from(format!("[search] serpapi client init {} ", e)));
            }
        };

        let full_url = reqwest::Url::parse_with_params(&url, &setting)?;
        let client_res = client.get(full_url).send().await;

        let response = match client_res {
            Ok(result) => {
                let status = result.status();
                log::debug!("[search] serpapi client response status {}", status);
                match status {
                    StatusCode::OK => {
                        let contents = result.bytes().await?;
                        String::from_utf8(contents.to_vec())?
                    }
                    _ => {
                        let contents = result.bytes().await?;
                        return Err(Box::from(format!(
                            "[search] serpapi client {}",
                            String::from_utf8(contents.to_vec())?
                        )));
                    }
                }
            }
            Err(e) => {
                return Err(Box::from(format!("[search] serpapi client response {}", e)));
            }
        };

        let final_response = match engine {
            x if x.contains("ai") => {
                let ai: AiOverview = serde_json::from_str(&response)?;
                serde_json::to_string_pretty(&ai)?
            }
            _ => {
                let sr: SearchResults = serde_json::from_str(&response)?;
                serde_json::to_string_pretty(&sr)?
            }
        };
        let elapsed = start.elapsed();
        let msg = format!(
            "[search] serpapi client completed successfully in {:?}",
            elapsed
        );
        log::info!("{}", msg);
        println!("{}", final_response);
        *CURRENT_BUFFER.lock()? = final_response;
        Ok(msg)
    }
}
