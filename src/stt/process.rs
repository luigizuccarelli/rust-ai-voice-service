use crate::config::load::ConfigParameters;
use crate::controller::workflow::WorkflowItem;
use crate::tts::process::speak;
use bytes::{BufMut, Bytes, BytesMut};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat};
use crossbeam::channel::RecvError;
use custom_logger as log;
use deepgram::Deepgram;
use deepgram::DeepgramError;
use deepgram::common::options::Encoding;
use deepgram::common::stream_response::Word;
use futures::SinkExt;
use futures::channel::mpsc::{self, Receiver as FuturesReceiver};
use futures::stream::StreamExt;
use std::io::Write;
use std::process;
use std::thread;

macro_rules! create_stream {
    ($device:ident, $config:expr, $sync_tx:ident, $sample_type:ty) => {
        $device
            .build_input_stream(
                &$config.into(),
                move |data: &[$sample_type], _: &_| {
                    let mut bytes = BytesMut::with_capacity(data.len() * 2);
                    for sample in data {
                        bytes.put_i16_le(sample.to_sample());
                    }
                    $sync_tx.send(bytes.freeze()).unwrap();
                },
                |_| panic!(),
                None,
            )
            .unwrap()
    };
}

fn microphone_as_stream() -> FuturesReceiver<Result<Bytes, RecvError>> {
    let (sync_tx, sync_rx) = crossbeam::channel::unbounded();
    let (mut async_tx, async_rx) = mpsc::channel(1);

    thread::spawn(move || {
        let host = cpal::default_host();
        let device = host.default_input_device().unwrap();
        let config = device.default_input_config().unwrap();

        let stream = match config.sample_format() {
            SampleFormat::F32 => create_stream!(device, config, sync_tx, f32),
            SampleFormat::I16 => create_stream!(device, config, sync_tx, i16),
            SampleFormat::U16 => create_stream!(device, config, sync_tx, u16),
            sample_format => {
                log::error!("[microphone_as_stream] unsupported sample format: {sample_format:?}");
                process::exit(1);
            }
        };

        stream.play().unwrap();

        loop {
            thread::park();
        }
    });

    tokio::spawn(async move {
        loop {
            let data = sync_rx.recv();
            let x = async_tx.send(data).await;
            match x {
                Ok(_data) => {}
                Err(_err) => {
                    process::exit(1);
                }
            }
        }
    });
    async_rx
}

pub async fn execute(config: ConfigParameters) -> Result<(), DeepgramError> {
    let dg_client = Deepgram::new(&config.deepgram_token.trim())?;
    let mut results = dg_client
        .transcription()
        .stream_request()
        .keep_alive()
        .encoding(Encoding::Linear16)
        .sample_rate(44100)
        .channels(2)
        .stream(microphone_as_stream())
        .await?;

    log::info!("[execute] using speech-to-text service");
    log::info!("[execute] deepgram request id: {}", results.request_id());
    println!();
    print!("stt-prompt> ");
    std::io::stdout().flush().unwrap();
    let mut input = String::new();
    let mut exit = false;
    while let Some(result) = results.next().await {
        let response = serde_json::to_value(&result.unwrap())?;
        let alternatives = response
            .get("channel")
            .unwrap()
            .get("alternatives")
            .unwrap();
        let words = alternatives[0].get("words").unwrap().as_array().unwrap();
        for word in words.iter() {
            if word.is_object() {
                let obj: Word = serde_json::from_value(word.clone())?;
                match obj.word.as_str() {
                    "send" => {
                        println!();
                        if !input.trim().is_empty() {
                            let mut wi = WorkflowItem::new("one", config.clone());
                            match wi.run(std::mem::take(&mut input)).await {
                                Ok(response) => {
                                    if let Err(error) =
                                        speak(&response, &config.deepgram_token).await
                                    {
                                        log::error!("[execute] text-to-speech failed: {}", error);
                                    }
                                }
                                Err(error) => log::error!("[execute] workflow failed: {}", error),
                            }
                        }
                        print!("stt-prompt> ");
                        std::io::stdout().flush()?;
                        input = String::new();
                    }
                    "cancel" => {
                        println!("cancelled");
                        print!("stt-prompt> ");
                        std::io::stdout().flush()?;
                        input = String::new();
                    }
                    "exit" => {
                        println!();
                        log::warn!("[execute] exiting speech to text service");
                        exit = true;
                        break;
                    }
                    _ => {
                        print!("{} ", obj.word);
                        std::io::stdout().flush().unwrap();
                        input.push_str(&format!("{} ", obj.word));
                    }
                }
            }
        }
        if exit {
            break;
        }
    }
    Ok(())
}
