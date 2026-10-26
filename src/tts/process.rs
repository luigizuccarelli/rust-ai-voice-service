//! Stream Deepgram Aura PCM directly to the default sound card (no audio file).
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat, StreamConfig};
use reqwest::Client;
use std::error::Error;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

const SPEECH_RATE: u32 = 24_000;
const MODEL: &str = "aura-2-draco-en";

type TtsResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// Synthesise a complete response while playing each network chunk as it arrives.
/// Playback waits for the final sample before returning, so consecutive responses
/// cannot interrupt each other. Audio is only kept in small in-memory buffers.
pub async fn speak(text: &str, token: &str) -> TtsResult<()> {
    if text.trim().is_empty() {
        return Ok(());
    }
    let response = Client::new()
        .post("https://api.deepgram.com/v1/speak")
        .query(&[
            ("model", MODEL),
            ("encoding", "linear16"),
            ("container", "none"),
            ("sample_rate", "24000"),
        ])
        .header("Authorization", format!("Token {}", token.trim()))
        .json(&serde_json::json!({ "text": text }))
        .send()
        .await?
        .error_for_status()?;

    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no default audio output device")?;
    let supported = device.default_output_config()?;
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let (tx, rx) = mpsc::channel(8);
    let (done_tx, done_rx) = oneshot::channel();
    let stream = output_stream(&device, &config, sample_format, rx, done_tx)?;
    stream.play()?;

    let mut response = response;
    let mut leftover = None;
    while let Some(chunk) = response.chunk().await? {
        let samples = decode_pcm(&chunk, &mut leftover);
        // A bounded channel applies backpressure to the HTTP response without
        // ever blocking the audio callback or buffering the whole recording.
        if !samples.is_empty() {
            tx.send(samples).await.map_err(|_| "audio output stopped")?;
        }
    }
    if leftover.is_some() {
        return Err("Deepgram returned a truncated PCM sample".into());
    }
    drop(tx);
    done_rx.await.map_err(|_| "audio output stopped")??;
    Ok(())
}

// HTTP chunk boundaries need not coincide with 16-bit PCM sample boundaries.
fn decode_pcm(bytes: &[u8], leftover: &mut Option<u8>) -> Vec<i16> {
    let mut samples = Vec::with_capacity((bytes.len() + 1) / 2);
    let mut iter = bytes.iter().copied();
    if let Some(first) = leftover.take() {
        if let Some(second) = iter.next() {
            samples.push(i16::from_le_bytes([first, second]));
        } else {
            *leftover = Some(first);
            return samples;
        }
    }
    while let Some(first) = iter.next() {
        if let Some(second) = iter.next() {
            samples.push(i16::from_le_bytes([first, second]));
        } else {
            *leftover = Some(first);
        }
    }
    samples
}

struct Playback {
    rx: mpsc::Receiver<Vec<i16>>,
    chunk: Vec<i16>,
    index: usize,
    current: f32,
    next: f32,
    phase: f64,
    started: bool,
    tail: bool,
    closed: bool,
    done: Arc<Mutex<Option<oneshot::Sender<TtsResult<()>>>>>,
}

impl Playback {
    fn pop_sample(&mut self) -> Option<f32> {
        loop {
            if let Some(&sample) = self.chunk.get(self.index) {
                self.index += 1;
                return Some(sample as f32 / 32768.0);
            }
            match self.rx.try_recv() {
                Ok(chunk) => {
                    self.chunk = chunk;
                    self.index = 0;
                }
                Err(mpsc::error::TryRecvError::Empty) => return None,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    self.closed = true;
                    return None;
                }
            }
        }
    }

    fn frame(&mut self, step: f64) -> f32 {
        if !self.started {
            let Some(first) = self.pop_sample() else {
                if self.closed
                    && let Some(done) = self.done.lock().unwrap().take()
                {
                    let _ = done.send(Ok(()));
                }
                return 0.0;
            };
            self.current = first;
            self.next = self.pop_sample().unwrap_or(first);
            self.started = true;
        }
        let value = self.current + (self.next - self.current) * self.phase as f32;
        if self.tail {
            self.started = false;
            self.tail = false;
            return value;
        }
        self.phase += step;
        while self.phase >= 1.0 {
            self.phase -= 1.0;
            self.current = self.next;
            if let Some(next) = self.pop_sample() {
                self.next = next;
            } else {
                // Render the final sample before signalling completion. On a
                // network gap, follow it with silence until more data arrives.
                self.tail = true;
                self.phase = 0.0;
                break;
            }
        }
        value
    }
}

fn output_stream(
    device: &cpal::Device,
    config: &StreamConfig,
    format: SampleFormat,
    rx: mpsc::Receiver<Vec<i16>>,
    done: oneshot::Sender<TtsResult<()>>,
) -> TtsResult<cpal::Stream> {
    let channels = config.channels as usize;
    let step = SPEECH_RATE as f64 / config.sample_rate.0 as f64;
    let done = Arc::new(Mutex::new(Some(done)));
    let error_done = Arc::clone(&done);
    let mut playback = Playback {
        rx,
        chunk: Vec::new(),
        index: 0,
        current: 0.0,
        next: 0.0,
        phase: 0.0,
        started: false,
        tail: false,
        closed: false,
        done,
    };

    macro_rules! build {
        ($sample:ty) => {{
            // The audio callback cannot block: consume only already-received PCM.
            let callback = move |output: &mut [$sample], _: &cpal::OutputCallbackInfo| {
                for frame in output.chunks_mut(channels) {
                    let value = playback.frame(step);
                    for sample in frame {
                        *sample = <$sample as Sample>::from_sample(value);
                    }
                }
            };
            device.build_output_stream(
                config,
                callback,
                move |err| {
                    custom_logger::error!("[tts] audio output error: {}", err);
                    if let Some(done) = error_done.lock().unwrap().take() {
                        let _ = done.send(Err(format!("audio output error: {err}").into()));
                    }
                },
                None,
            )?
        }};
    }

    Ok(match format {
        SampleFormat::F32 => build!(f32),
        SampleFormat::I16 => build!(i16),
        SampleFormat::U16 => build!(u16),
        _ => return Err(format!("unsupported audio output sample format: {format:?}").into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_decodes_across_chunk_boundaries() {
        let mut leftover = None;
        assert!(decode_pcm(&[0x34], &mut leftover).is_empty());
        assert_eq!(
            decode_pcm(&[0x12, 0xfe, 0xff, 0xab], &mut leftover),
            vec![0x1234, -2]
        );
        assert_eq!(
            decode_pcm(&[0xcd], &mut leftover),
            vec![i16::from_le_bytes([0xab, 0xcd])]
        );
        assert_eq!(leftover, None);
    }

    #[test]
    fn playback_drains_before_signalling_completion() {
        let (tx, rx) = mpsc::channel(1);
        tx.try_send(vec![0, 16384]).unwrap();
        drop(tx);
        let (done_tx, mut done_rx) = oneshot::channel();
        let mut playback = Playback {
            rx,
            chunk: Vec::new(),
            index: 0,
            current: 0.0,
            next: 0.0,
            phase: 0.0,
            started: false,
            tail: false,
            closed: false,
            done: Arc::new(Mutex::new(Some(done_tx))),
        };
        assert_eq!(playback.frame(0.5), 0.0);
        assert_eq!(playback.frame(0.5), 0.25);
        assert_eq!(playback.frame(0.5), 0.5);
        assert!(done_rx.try_recv().is_err());
        assert_eq!(playback.frame(0.5), 0.0);
        assert!(done_rx.try_recv().unwrap().is_ok());
    }
}
