use crate::cli::schema::Cli;
use crate::config::load::{ConfigInterface, ImplConfigInterface};
use crate::stt::process::execute;
use clap::Parser;
use custom_logger as log;
use std::env;
use std::process;
use std::sync::LazyLock;
use std::sync::Mutex;

mod cli;
mod clients;
mod config;
mod controller;
mod stt;
mod tts;
mod typesafe_ai;

static CURRENT_BUFFER: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // rustls 0.23 cannot auto-select a process-level CryptoProvider when more
    // than one backend is compiled in. Our dependency graph enables both:
    //   - `ring`        via deepgram -> reqwest 0.12 (rustls-tls-webpki-roots)
    //   - `aws-lc-rs`   via reqwest 0.13 (default-tls -> rustls)
    // Install one explicitly, before any TLS config/client is created, so the
    // service does not panic with "Could not automatically determine the
    // process-level CryptoProvider from Rustls crate features".
    if rustls::crypto::ring::default_provider()
        .install_default()
        .is_err()
    {
        eprintln!("[main] rustls CryptoProvider was already installed, keeping existing provider");
    }

    let args = Cli::parse();
    let config = args.config;
    let impl_config = ImplConfigInterface {};

    // read and parse config
    let params_res = impl_config.read(config);

    match params_res {
        Ok(params) => {
            let level = match params.log_level.as_str() {
                "debug" => log::LevelFilter::Debug,
                "trace" => log::LevelFilter::Trace,
                &_ => log::LevelFilter::Info,
            };

            // setup logging
            log::Logging::new().with_level(level).init()?;

            println!();
            log::info!("application : {}", env!("CARGO_PKG_NAME"));
            log::info!("author      : {}", env!("CARGO_PKG_AUTHORS"));
            log::info!("version     : {}", env!("CARGO_PKG_VERSION"));
            println!();

            let res = execute(params).await;
            match res {
                Ok(_) => log::info!("[main] exited"),
                Err(e) => {
                    log::error!("[main] {}", e);
                    process::exit(1);
                }
            }
        }
        Err(e) => {
            // logger might not be initialized
            eprintln!("[main] {}", e);
            std::process::exit(1);
        }
    }
    Ok(())
}
