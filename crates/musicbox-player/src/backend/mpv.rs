use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use crate::backend::{AudioBackend, BackendEvent, TrackSource};
use crate::error::{PlayerError, Result};

pub struct MpvBackend {
    extra_params: Vec<String>,
    child: Option<Child>,
    ipc_path: Option<PathBuf>,
    events_tx: broadcast::Sender<BackendEvent>,
    alive: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    cancel: CancellationToken,
    last_position: Arc<std::sync::Mutex<f64>>,
}

impl MpvBackend {
    pub fn new(extra_params: Vec<String>) -> Self {
        let (events_tx, _) = broadcast::channel(128);
        Self {
            extra_params,
            child: None,
            ipc_path: None,
            events_tx,
            alive: Arc::new(AtomicBool::new(false)),
            paused: Arc::new(AtomicBool::new(false)),
            cancel: CancellationToken::new(),
            last_position: Arc::new(std::sync::Mutex::new(0.0)),
        }
    }

    async fn send_command(&self, command: Value) -> Result<()> {
        let Some(ref path) = self.ipc_path else {
            return Err(PlayerError::NoActiveTrack);
        };
        let mut stream = UnixStream::connect(path)
            .await
            .map_err(|e| PlayerError::Api(format!("mpv IPC connect failed: {e}")))?;
        let payload = format!("{}\n", json!({ "command": command }));
        stream.write_all(payload.as_bytes()).await?;
        Ok(())
    }

    async fn query_property(path: &PathBuf, name: &str) -> Option<Value> {
        let mut stream = UnixStream::connect(path).await.ok()?;
        let payload = format!("{}\n", json!({ "command": ["get_property", name] }));
        stream.write_all(payload.as_bytes()).await.ok()?;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        tokio::time::timeout(Duration::from_millis(250), reader.read_line(&mut line))
            .await
            .ok()?
            .ok()?;
        let resp: Value = serde_json::from_str(&line).ok()?;
        if resp.get("error").and_then(Value::as_str) == Some("success") {
            resp.get("data").cloned()
        } else {
            None
        }
    }

    fn format_audio_params(params: &Value) -> String {
        let mut parts = Vec::new();
        if let Some(rate) = params.get("samplerate").and_then(Value::as_f64)
            && rate > 0.0
        {
            let khz = rate / 1000.0;
            let s = format!("{khz:.1}");
            let trimmed = s.trim_end_matches('0').trim_end_matches('.');
            parts.push(format!("{trimmed}kHz"));
        }
        if let Some(fmt) = params.get("format").and_then(Value::as_str) {
            let f = fmt.to_ascii_lowercase();
            let bits = if f == "float" {
                "32bit".to_owned()
            } else if f == "double" {
                "64bit".to_owned()
            } else {
                let digits: String = f.chars().filter(|c| c.is_ascii_digit()).collect();
                if digits.is_empty() {
                    String::new()
                } else {
                    format!("{digits}bit")
                }
            };
            if !bits.is_empty() {
                parts.push(bits);
            }
        }
        parts.join(" ")
    }

    fn cleanup_ipc(&mut self) {
        if let Some(path) = self.ipc_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[async_trait]
impl AudioBackend for MpvBackend {
    fn name(&self) -> &'static str {
        "mpv"
    }

    fn supports_seek(&self) -> bool {
        true
    }

    async fn play(&mut self, source: TrackSource, initial_volume: u8) -> Result<()> {
        self.stop().await?;

        let ipc_path = std::env::temp_dir().join(format!(
            "musicbox-mpv-{}-{}.sock",
            std::process::id(),
            source.token
        ));
        let _ = std::fs::remove_file(&ipc_path);

        let mut cmd = Command::new("mpv");
        cmd.arg("--no-video")
            .arg("--really-quiet")
            .arg(format!("--input-ipc-server={}", ipc_path.display()))
            .arg(format!("--volume={initial_volume}"))
            .args(&self.extra_params)
            .arg(&source.url_or_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        let mut child = cmd.spawn().map_err(|e| {
            PlayerError::BackendUnavailable(format!("mpv unavailable: {e}"))
        })?;

        self.ipc_path = Some(ipc_path.clone());
        self.alive.store(true, Ordering::SeqCst);
        self.paused.store(false, Ordering::SeqCst);
        *self.last_position.lock().unwrap() = 0.0;

        let cancel = CancellationToken::new();
        self.cancel = cancel.clone();
        let events_tx = self.events_tx.clone();
        let alive = self.alive.clone();
        let paused = self.paused.clone();
        let last_pos = self.last_position.clone();
        let token = source.token;
        let duration_secs = source.duration_secs.max(1);

        tokio::spawn(async move {
            let mut pos: f64 = 0.0;
            let mut last_tick = Instant::now();
            let mut audio_info_loaded = false;
            let mut interval = tokio::time::interval(Duration::from_millis(250));

            loop {
                tokio::select! {
                    _ = cancel.cancelled() => {
                        let _ = child.kill().await;
                        let _ = child.wait().await;
                        alive.store(false, Ordering::SeqCst);
                        let _ = std::fs::remove_file(&ipc_path);
                        return;
                    }
                    status = child.wait() => {
                        alive.store(false, Ordering::SeqCst);
                        let _ = std::fs::remove_file(&ipc_path);
                        match status {
                            Ok(st) if st.success() => {
                                let _ = events_tx.send(BackendEvent::Eof {
                                    token,
                                    played_secs: pos,
                                });
                            }
                            Ok(st) => {
                                let _ = events_tx.send(BackendEvent::Error {
                                    token,
                                    message: format!("mpv exited with {st}"),
                                });
                            }
                            Err(e) => {
                                let _ = events_tx.send(BackendEvent::Error {
                                    token,
                                    message: format!("mpv wait error: {e}"),
                                });
                            }
                        }
                        return;
                    }
                    _ = interval.tick() => {
                        let now = Instant::now();
                        if !paused.load(Ordering::SeqCst) {
                            if let Some(tp) = Self::query_property(&ipc_path, "time-pos").await
                                .and_then(|v| v.as_f64())
                            {
                                pos = tp;
                            } else {
                                pos = (pos + (now - last_tick).as_secs_f64()).min(duration_secs as f64);
                            }
                            *last_pos.lock().unwrap() = pos;
                            let _ = events_tx.send(BackendEvent::Progress {
                                token,
                                position_secs: pos,
                                duration_secs,
                            });
                            if !audio_info_loaded
                                && let Some(ap) = Self::query_property(&ipc_path, "audio-params").await
                            {
                                let label = Self::format_audio_params(&ap);
                                if !label.is_empty() {
                                    audio_info_loaded = true;
                                    let _ = events_tx.send(BackendEvent::AudioQuality { token, label });
                                }
                            }
                        }
                        last_tick = now;
                    }
                }
            }
        });

        // Child ownership moved into monitor task; cancellation kills it cleanly.
        self.child = None;
        Ok(())
    }

    async fn pause(&mut self) -> Result<()> {
        self.paused.store(true, Ordering::SeqCst);
        self.send_command(json!(["set_property", "pause", true])).await
    }

    async fn resume(&mut self) -> Result<()> {
        self.paused.store(false, Ordering::SeqCst);
        self.send_command(json!(["set_property", "pause", false])).await
    }

    async fn stop(&mut self) -> Result<()> {
        self.cancel.cancel();
        if let Some(mut c) = self.child.take() {
            let _ = c.kill().await;
            let _ = c.wait().await;
        }
        self.alive.store(false, Ordering::SeqCst);
        self.cleanup_ipc();
        Ok(())
    }

    async fn set_volume(&mut self, volume: u8) -> Result<()> {
        if let Err(e) = self
            .send_command(json!(["set_property", "volume", volume]))
            .await
        {
            debug!("mpv set_volume skipped: {e}");
        }
        Ok(())
    }

    async fn seek(&mut self, position: Duration, relative: bool) -> Result<f64> {
        let secs = position.as_secs_f64();
        let mode = if relative { "relative" } else { "absolute" };
        self.send_command(json!(["seek", secs, mode])).await?;
        let mut guard = self.last_position.lock().unwrap();
        if relative {
            *guard = (*guard + secs).max(0.0);
        } else {
            *guard = secs;
        }
        Ok(*guard)
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn subscribe(&self) -> broadcast::Receiver<BackendEvent> {
        self.events_tx.subscribe()
    }
}

impl Drop for MpvBackend {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(ref path) = self.ipc_path {
            if let Err(e) = std::fs::remove_file(path) {
                warn!("failed removing mpv ipc: {e}");
            }
        }
    }
}
