use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{Mutex, broadcast};
use tokio_util::sync::CancellationToken;

use crate::backend::{AudioBackend, BackendEvent, TrackSource};
use crate::error::{PlayerError, Result};

pub struct Mpg123Backend {
    extra_params: Vec<String>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    events_tx: broadcast::Sender<BackendEvent>,
    alive: Arc<AtomicBool>,
    cancel: CancellationToken,
}

impl Mpg123Backend {
    pub fn new(extra_params: Vec<String>) -> Self {
        let (events_tx, _) = broadcast::channel(128);
        Self {
            extra_params,
            stdin: Arc::new(Mutex::new(None)),
            events_tx,
            alive: Arc::new(AtomicBool::new(false)),
            cancel: CancellationToken::new(),
        }
    }

    async fn send_line(&self, line: &str) -> Result<()> {
        let mut guard = self.stdin.lock().await;
        if let Some(stdin) = guard.as_mut() {
            stdin.write_all(line.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
            stdin.flush().await?;
        }
        Ok(())
    }
}

#[async_trait]
impl AudioBackend for Mpg123Backend {
    fn name(&self) -> &'static str {
        "mpg123"
    }

    fn supports_seek(&self) -> bool {
        false
    }

    async fn play(&mut self, source: TrackSource, initial_volume: u8) -> Result<()> {
        self.stop().await?;

        let mut cmd = Command::new("mpg123");
        cmd.arg("-R")
            .args(&self.extra_params)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd.spawn().map_err(|e| {
            PlayerError::BackendUnavailable(format!("mpg123 unavailable: {e}"))
        })?;

        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| PlayerError::BackendUnavailable("mpg123 stdout missing".into()))?;
        *self.stdin.lock().await = stdin;
        self.alive.store(true, Ordering::SeqCst);

        self.send_line(&format!("V {initial_volume}")).await?;
        self.send_line(&format!("L {}", source.url_or_path)).await?;

        let cancel = CancellationToken::new();
        self.cancel = cancel.clone();
        let events_tx = self.events_tx.clone();
        let alive = self.alive.clone();
        let token = source.token;

        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout).lines();
            let mut frame_cnt: u64 = 0;
            let mut last_pos: f64 = 0.0;

            loop {
                tokio::select! {
                    _ = cancel.cancelled() => {
                        let _ = child.kill().await;
                        let _ = child.wait().await;
                        alive.store(false, Ordering::SeqCst);
                        return;
                    }
                    line_res = reader.next_line() => {
                        match line_res {
                            Ok(Some(line)) => {
                                let trimmed = line.trim();
                                if let Some(rest) = trimmed.strip_prefix("@F ") {
                                    let parts: Vec<&str> = rest.split_whitespace().collect();
                                    if parts.len() >= 4
                                        && let (Ok(elapsed), Ok(remaining)) = (
                                            parts[2].parse::<f64>(),
                                            parts[3].parse::<f64>(),
                                        )
                                    {
                                        frame_cnt += 1;
                                        last_pos = elapsed;
                                        let _ = events_tx.send(BackendEvent::Progress {
                                            token,
                                            position_secs: elapsed,
                                            duration_secs: (elapsed + remaining) as u64,
                                        });
                                    }
                                } else if trimmed.starts_with("@E") {
                                    alive.store(false, Ordering::SeqCst);
                                    let _ = child.kill().await;
                                    let _ = events_tx.send(BackendEvent::Error {
                                        token,
                                        message: trimmed.to_owned(),
                                    });
                                    return;
                                } else if trimmed == "@P 0" {
                                    alive.store(false, Ordering::SeqCst);
                                    let _ = child.kill().await;
                                    if frame_cnt > 0 {
                                        let _ = events_tx.send(BackendEvent::Eof {
                                            token,
                                            played_secs: last_pos,
                                        });
                                    } else {
                                        let _ = events_tx.send(BackendEvent::Error {
                                            token,
                                            message: "mpg123 stopped at 0 frames (copyright or empty stream)".into(),
                                        });
                                    }
                                    return;
                                }
                            }
                            Ok(None) | Err(_) => {
                                alive.store(false, Ordering::SeqCst);
                                let _ = child.wait().await;
                                if frame_cnt > 0 {
                                    let _ = events_tx.send(BackendEvent::Eof {
                                        token,
                                        played_secs: last_pos,
                                    });
                                }
                                return;
                            }
                        }
                    }
                }
            }
        });

        Ok(())
    }

    async fn pause(&mut self) -> Result<()> {
        self.send_line("P").await
    }

    async fn resume(&mut self) -> Result<()> {
        self.send_line("P").await
    }

    async fn stop(&mut self) -> Result<()> {
        let _ = self.send_line("Q").await;
        self.cancel.cancel();
        *self.stdin.lock().await = None;
        self.alive.store(false, Ordering::SeqCst);
        Ok(())
    }

    async fn set_volume(&mut self, volume: u8) -> Result<()> {
        self.send_line(&format!("V {volume}")).await
    }

    async fn seek(&mut self, _position: Duration, _relative: bool) -> Result<f64> {
        Err(PlayerError::NotSupported(
            "mpg123 后端不支持 seek；请将 player_backend 配置为 native 或 mpv".into(),
        ))
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn subscribe(&self) -> broadcast::Receiver<BackendEvent> {
        self.events_tx.subscribe()
    }
}

impl Drop for Mpg123Backend {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
