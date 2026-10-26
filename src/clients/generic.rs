use crate::CURRENT_BUFFER;
use crate::clients::pretty_json;
use custom_logger as log;
use hyper::StatusCode;
use reqwest::Client;
use std::time::Duration;
use std::time::Instant;

pub trait GenericClientInterface {
    async fn run(url: String, payload: String) -> Result<String, Box<dyn std::error::Error>>;
}

pub struct GenericClient {}

impl GenericClientInterface for GenericClient {
    async fn run(url: String, payload: String) -> Result<String, Box<dyn std::error::Error>> {
        log::debug!("[run] executing generic client endpoint");
        log::debug!("[run] executing generic client url {}", url);

        let start = Instant::now();

        let client_res = Client::builder()
            .danger_accept_invalid_certs(true)
            .http1_title_case_headers()
            .timeout(Duration::new(1200, 0))
            .build();

        let client = match client_res {
            Ok(client) => {
                log::debug!("[run] generic client created");
                client
            }
            Err(e) => {
                return Err(Box::from(format!("[run] generic client init {} ", e)));
            }
        };

        let client_res = client
            .post(url)
            .header("Content-Type", "application/json")
            .header("document-access", "true")
            .body(payload)
            .send()
            .await;

        let response = match client_res {
            Ok(result) => {
                let status = result.status();
                log::debug!("[run] generic client response status {}", status);
                match status {
                    StatusCode::OK => {
                        let contents = result.bytes().await?;
                        pretty_json(&String::from_utf8(contents.to_vec())?)
                    }
                    _ => {
                        let contents = result.bytes().await?;
                        return Err(Box::from(format!(
                            "[run] generic client {}",
                            String::from_utf8(contents.to_vec())?
                        )));
                    }
                }
            }
            Err(e) => {
                return Err(Box::from(format!("[run] generic client response {}", e)));
            }
        };

        let elapsed = start.elapsed();
        let msg = format!(
            "[run] generic client completed successfully in {:?}",
            elapsed
        );
        log::info!("[run] {}", msg);
        println!("{}", response);
        *CURRENT_BUFFER.lock()? = response;
        Ok(msg)
    }
}
