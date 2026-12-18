use serde_derive::{Deserialize, Serialize};
use std::fs;
use std::fs::File;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LoadConfigParameters {
    pub log_level: String,
    pub document_server_url: String,
    pub llm_model: String,
    pub llm_token_file: String,
    pub llm_url: String,
    pub gmail_token_file: String,
    pub gmail_user: String,
    pub serpapi_url: String,
    pub serpapi_token_file: String,
    pub serpapi_engine: String,
    pub typesafe_ai_url: String,
    pub typesafe_ai_token_file: String,
    pub deepgram_token_file: String,
    pub save_to_tmp: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ConfigParameters {
    pub log_level: String,
    pub document_server_url: String,
    pub llm_model: String,
    pub llm_url: String,
    pub gmail_user: String,
    pub serpapi_url: String,
    pub serpapi_engine: String,
    pub typesafe_ai_url: String,
    pub gmail_token: String,
    pub deepgram_token: String,
    pub llm_token: String,
    pub serpapi_token: String,
    pub typesafe_ai_token: String,
    pub save_to_tmp: bool,
}

pub trait ConfigInterface {
    fn read(&self, dir: String) -> Result<ConfigParameters, Box<dyn std::error::Error>>;
}

#[derive(Debug, Clone)]
pub struct ImplConfigInterface {}

impl ConfigInterface for ImplConfigInterface {
    fn read(&self, name: String) -> Result<ConfigParameters, Box<dyn std::error::Error>> {
        let json_data = File::open(&name)?;
        let lcp: LoadConfigParameters = serde_json::from_reader(json_data)?;

        let llm_token = read_token_file(lcp.llm_token_file);
        let gmail_token = read_token_file(lcp.gmail_token_file);
        let serpapi_token = read_token_file(lcp.serpapi_token_file);
        let deepgram_token = read_token_file(lcp.deepgram_token_file);
        let typesafe_ai_token = read_token_file(lcp.typesafe_ai_token_file);

        let cp = ConfigParameters {
            log_level: lcp.log_level,
            document_server_url: lcp.document_server_url,
            llm_model: lcp.llm_model,
            llm_url: lcp.llm_url,
            gmail_user: lcp.gmail_user,
            serpapi_url: lcp.serpapi_url,
            serpapi_engine: lcp.serpapi_engine,
            typesafe_ai_url: lcp.typesafe_ai_url,
            gmail_token,
            deepgram_token,
            llm_token,
            serpapi_token,
            typesafe_ai_token,
            save_to_tmp: lcp.save_to_tmp,
        };
        Ok(cp)
    }
}

fn read_token_file(tf: String) -> String {
    let token_res = fs::read_to_string(&tf);
    match token_res {
        Ok(token) => token.trim().to_string(),
        Err(e) => {
            eprintln!("[main] reading file {} : {}", tf, e);
            std::process::exit(1);
        }
    }
}
