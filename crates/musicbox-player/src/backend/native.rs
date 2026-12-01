use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use rodio::{Decoder, OutputStream, Sink, Source};
use tempfile::NamedTempFile;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use crate::backend::{AudioBackend, BackendEvent, TrackSource};
use crate::error::{PlayerError, Result};

struct DownloadState {
    written: u64,
    total: Option<u64>,
    finished: bool,
    cancelled: bool,
    error: Option<String>,
}

struct ProgressiveReader {
    file: File,
    pos: u64,
    state: Arc<(Mutex<DownloadState>, Condvar)>,
    _temp_guard: Arc<NamedTempFile>,
}

impl Read for ProgressiveReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let (lock, cvar) = &*self.state;
        let mut st = lock.lock().unwrap();
        while self.pos >= st.written && !st.finished && !st.cancelled {
            st = cvar.wait(st).unwrap();
        }
        if st.cancelled {
            return Ok(0);
        }
        if let Some(ref err) = st.error
            && self.pos >= st.written
        {
            return Err(io::Error::other(err.clone()));
        }
        let avail = st.written.saturating_sub(self.pos) as usize;
        if avail == 0 {
            return Ok(0);
        }
        drop(st);

        let to_read = buf.len().min(avail);
        self.file.seek(SeekFrom::Start(self.pos))?;
        let n = self.file.read(&mut buf[..to_read])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for ProgressiveReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target: i64 = match pos {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::Current(delta) => self.pos as i64 + delta,
            SeekFrom::End(delta) => {
                let (lock, cvar) = &*self.state;
                let mut st = lock.lock().unwrap();
                let total = if let Some(t) = st.total {
                    t
                } else {
                    while !st.finished && !st.cancelled {
                        st = cvar.wait(st).unwrap();
                    }
                    st.written
                };
                total as i64 + delta
            }
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "negative seek position",
            ));
        }
        let target_u64 = target as u64;
        // Wait until target byte is available if seeking ahead
        {
            let (lock, cvar) = &*self.state;
            let mut st = lock.lock().unwrap();
            while target_u64 > st.written && !st.finished && !st.cancelled {
                st = cvar.wait(st).unwrap();
            }
            if st.cancelled {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "playback cancelled",
                ));
            }
            // Match POSIX File::seek semantics: never silently clamp to `written`,
            // because Symphonia treats mismatched seek return offsets as fatal SeekError.
            self.pos = target_u64;
        }
        self.file.seek(SeekFrom::Start(self.pos))
    }
}

enum WorkerSource {
    LocalFile(PathBuf),
    Progressive(ProgressiveReader),
}

enum WorkerCmd {
    Play {
        source: WorkerSource,
        token: u64,
        duration_secs: u64,
        volume: u8,
        reply: mpsc::Sender<std::result::Result<(), String>>,
    },
    Pause,
    Resume,
    Stop,
    SetVolume(u8),
    Seek {
        target: Duration,
        relative: bool,
        reply: mpsc::Sender<std::result::Result<f64, String>>,
    },
}

pub struct NativeBackend {
    http: reqwest::Client,
    cmd_tx: mpsc::Sender<WorkerCmd>,
    events_tx: broadcast::Sender<BackendEvent>,
    alive: Arc<AtomicBool>,
    cancel: Mutex<CancellationToken>,
}

impl NativeBackend {
    pub fn new(http: reqwest::Client) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let (events_tx, _) = broadcast::channel(128);
        let alive = Arc::new(AtomicBool::new(false));

        let events_clone = events_tx.clone();
        let alive_clone = alive.clone();
        std::thread::Builder::new()
            .name("musicbox-native-audio".into())
            .spawn(move || audio_worker_loop(cmd_rx, events_clone, alive_clone))
            .expect("spawn native audio worker");

        Self {
            http,
            cmd_tx,
            events_tx,
            alive,
            cancel: Mutex::new(CancellationToken::new()),
        }
    }

    fn cancel_active_download(&self) {
        if let Ok(mut guard) = self.cancel.lock() {
            guard.cancel();
            *guard = CancellationToken::new();
        }
    }

    fn current_cancel_token(&self) -> CancellationToken {
        self.cancel
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| CancellationToken::new())
    }
}

fn format_sample_rate(rate: u32) -> String {
    let khz = rate as f64 / 1000.0;
    let s = format!("{khz:.1}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed}kHz")
}

fn audio_worker_loop(
    cmd_rx: mpsc::Receiver<WorkerCmd>,
    events_tx: broadcast::Sender<BackendEvent>,
    alive: Arc<AtomicBool>,
) {
    let mut output: Option<(OutputStream, rodio::OutputStreamHandle)> = None;
    let mut active_sink: Option<Sink> = None;
    let mut active_token: u64 = 0;
    let mut active_duration: u64 = 0;
    let mut last_pos_secs: f64 = 0.0;

    loop {
        match cmd_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(WorkerCmd::Play {
                source,
                token,
                duration_secs,
                volume,
                reply,
            }) => {
                if let Some(old) = active_sink.take() {
                    old.stop();
                }
                alive.store(false, Ordering::SeqCst);

                if output.is_none() {
                    match OutputStream::try_default() {
                        Ok(o) => output = Some(o),
                        Err(e) => {
                            let _ = reply.send(Err(format!("audio output init failed: {e}")));
                            continue;
                        }
                    }
                }
                let (_, handle) = output.as_ref().unwrap();
                let sink = match Sink::try_new(handle) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = reply.send(Err(format!("audio sink init failed: {e}")));
                        continue;
                    }
                };

                let decode_res: std::result::Result<(u32, Option<Duration>), String> = match source {
                    WorkerSource::LocalFile(path) => match File::open(&path) {
                        Ok(f) => match catch_unwind(AssertUnwindSafe(|| {
                            Decoder::new(std::io::BufReader::new(f))
                        })) {
                            Ok(Ok(dec)) => {
                                let sr = dec.sample_rate();
                                let dur = dec.total_duration();
                                sink.append(dec);
                                Ok((sr, dur))
                            }
                            Ok(Err(e)) => Err(format!("本地音频解码失败: {e}")),
                            Err(_) => Err("本地音频解码失败（音频文件头异常或格式不受支持）".into()),
                        },
                        Err(e) => Err(format!("打开本地音频失败: {e}")),
                    },
                    WorkerSource::Progressive(reader) => match catch_unwind(AssertUnwindSafe(|| {
                        Decoder::new(reader)
                    })) {
                        Ok(Ok(dec)) => {
                            let sr = dec.sample_rate();
                            let dur = dec.total_duration();
                            sink.append(dec);
                            Ok((sr, dur))
                        }
                        Ok(Err(e)) => Err(format!("音频解码失败（可能受版权限制或格式异常）: {e}")),
                        Err(_) => {
                            Err("音频解码失败（可能受版权限制或文件头异常，无法播放）".into())
                        }
                    },
                };

                match decode_res {
                    Ok((sample_rate, decoded_dur)) => {
                        sink.set_volume((volume as f32 / 100.0).clamp(0.0, 2.0));
                        sink.play();
                        active_token = token;
                        active_duration = decoded_dur
                            .map(|d| d.as_secs())
                            .filter(|&s| s > 0)
                            .unwrap_or(duration_secs);
                        last_pos_secs = 0.0;
                        active_sink = Some(sink);
                        alive.store(true, Ordering::SeqCst);
                        let _ = events_tx.send(BackendEvent::AudioQuality {
                            token,
                            label: format_sample_rate(sample_rate),
                        });
                        let _ = reply.send(Ok(()));
                    }
                    Err(err) => {
                        let _ = events_tx.send(BackendEvent::Error {
                            token,
                            message: err.clone(),
                        });
                        let _ = reply.send(Err(err));
                    }
                }
            }
            Ok(WorkerCmd::Pause) => {
                if let Some(sink) = &active_sink {
                    sink.pause();
                }
            }
            Ok(WorkerCmd::Resume) => {
                if let Some(sink) = &active_sink {
                    sink.play();
                }
            }
            Ok(WorkerCmd::Stop) => {
                if let Some(sink) = active_sink.take() {
                    sink.stop();
                }
                alive.store(false, Ordering::SeqCst);
            }
            Ok(WorkerCmd::SetVolume(vol)) => {
                if let Some(sink) = &active_sink {
                    sink.set_volume((vol as f32 / 100.0).clamp(0.0, 2.0));
                }
            }
            Ok(WorkerCmd::Seek {
                target,
                relative,
                reply,
            }) => {
                if let Some(sink) = &active_sink {
                    let cur = sink.get_pos();
                    let new_pos = if relative {
                        // relative seek handled by caller passing absolute or computed duration
                        target
                    } else {
                        target
                    };
                    let _ = cur;
                    match sink.try_seek(new_pos) {
                        Ok(()) => {
                            last_pos_secs = new_pos.as_secs_f64();
                            let _ = reply.send(Ok(last_pos_secs));
                        }
                        Err(e) => {
                            let _ = reply.send(Err(format!("seek failed: {e:?}")));
                        }
                    }
                } else {
                    let _ = reply.send(Err("no active playback".into()));
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(sink) = &active_sink {
                    if sink.empty() {
                        active_sink = None;
                        alive.store(false, Ordering::SeqCst);
                        let _ = events_tx.send(BackendEvent::Eof {
                            token: active_token,
                            played_secs: last_pos_secs,
                        });
                    } else {
                        last_pos_secs = sink.get_pos().as_secs_f64();
                        let _ = events_tx.send(BackendEvent::Progress {
                            token: active_token,
                            position_secs: last_pos_secs,
                            duration_secs: active_duration,
                        });
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[async_trait]
impl AudioBackend for NativeBackend {
    fn name(&self) -> &'static str {
        "native"
    }

    fn supports_seek(&self) -> bool {
        true
    }

    async fn play(&mut self, source: TrackSource, initial_volume: u8) -> Result<()> {
        self.cancel_active_download();
        let cancel = self.current_cancel_token();

        let worker_source = if source.is_local_file {
            WorkerSource::LocalFile(PathBuf::from(&source.url_or_path))
        } else {
            let resp = self
                .http
                .get(&source.url_or_path)
                .timeout(Duration::from_secs(120))
                .send()
                .await
                .map_err(|e| PlayerError::Api(format!("音频请求失败: {e}")))?
                .error_for_status()
                .map_err(|e| PlayerError::Api(format!("音频链接不可用: {e}")))?;

            // NetEase outer fallback URLs redirect copyrighted/VIP tracks to an HTML /404 page with HTTP 200.
            let final_path = resp.url().path().to_ascii_lowercase();
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_ascii_lowercase();
            if final_path.ends_with("/404")
                || content_type.starts_with("text/")
                || content_type.contains("html")
                || content_type.contains("json")
                || content_type.contains("xml")
            {
                return Err(PlayerError::Api(
                    "该歌曲受版权限制或无可用音源，无法播放".into(),
                ));
            }

            let content_len = resp.content_length();
            let temp = Arc::new(NamedTempFile::new()?);
            let write_path = temp.path().to_path_buf();
            let read_file = File::open(&write_path)?;
            let state = Arc::new((
                Mutex::new(DownloadState {
                    written: 0,
                    total: content_len,
                    finished: false,
                    cancelled: false,
                    error: None,
                }),
                Condvar::new(),
            ));

            let dl_state = state.clone();
            let dl_temp = temp.clone();
            tokio::spawn(async move {
                let mut writer = match OpenOptions::new().write(true).open(&write_path) {
                    Ok(f) => f,
                    Err(e) => {
                        let (lock, cvar) = &*dl_state;
                        let mut st = lock.lock().unwrap();
                        st.error = Some(e.to_string());
                        st.finished = true;
                        cvar.notify_all();
                        return;
                    }
                };
                let mut stream = resp.bytes_stream();
                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => {
                            let (lock, cvar) = &*dl_state;
                            let mut st = lock.lock().unwrap();
                            st.cancelled = true;
                            st.finished = true;
                            cvar.notify_all();
                            break;
                        }
                        chunk = stream.next() => {
                            match chunk {
                                Some(Ok(bytes)) => {
                                    if let Err(e) = writer.write_all(&bytes) {
                                        let (lock, cvar) = &*dl_state;
                                        let mut st = lock.lock().unwrap();
                                        st.error = Some(e.to_string());
                                        st.finished = true;
                                        cvar.notify_all();
                                        break;
                                    }
                                    let _ = writer.flush();
                                    let (lock, cvar) = &*dl_state;
                                    let mut st = lock.lock().unwrap();
                                    st.written += bytes.len() as u64;
                                    cvar.notify_all();
                                }
                                Some(Err(e)) => {
                                    warn!("stream download interrupted: {e}");
                                    let (lock, cvar) = &*dl_state;
                                    let mut st = lock.lock().unwrap();
                                    st.error = Some(e.to_string());
                                    st.finished = true;
                                    cvar.notify_all();
                                    break;
                                }
                                None => {
                                    let (lock, cvar) = &*dl_state;
                                    let mut st = lock.lock().unwrap();
                                    st.finished = true;
                                    cvar.notify_all();
                                    break;
                                }
                            }
                        }
                    }
                }
                drop(dl_temp);
            });

            // Wait briefly for initial audio header bytes (~64KB or EOF) before handing to decoder
            let wait_state = state.clone();
            let initial_written = tokio::task::spawn_blocking(move || {
                let (lock, cvar) = &*wait_state;
                let mut st = lock.lock().unwrap();
                while st.written < 65_536 && !st.finished && !st.cancelled {
                    st = cvar.wait(st).unwrap();
                }
                st.written
            })
            .await
            .map_err(|e| PlayerError::Api(e.to_string()))?;

            if initial_written == 0 {
                return Err(PlayerError::Api("音频数据为空，可能受版权限制".into()));
            }

            WorkerSource::Progressive(ProgressiveReader {
                file: read_file,
                pos: 0,
                state,
                _temp_guard: temp,
            })
        };

        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(WorkerCmd::Play {
                source: worker_source,
                token: source.token,
                duration_secs: source.duration_secs,
                volume: initial_volume,
                reply: reply_tx,
            })
            .map_err(|_| PlayerError::BackendUnavailable("native worker stopped".into()))?;

        let res = tokio::task::spawn_blocking(move || reply_rx.recv())
            .await
            .map_err(|e| PlayerError::Api(e.to_string()))?
            .map_err(|_| PlayerError::BackendUnavailable("native worker dropped reply".into()))?;

        res.map_err(|e| {
            debug!("native play error: {e}");
            PlayerError::BackendUnavailable(e)
        })
    }

    async fn pause(&mut self) -> Result<()> {
        let _ = self.cmd_tx.send(WorkerCmd::Pause);
        Ok(())
    }

    async fn resume(&mut self) -> Result<()> {
        let _ = self.cmd_tx.send(WorkerCmd::Resume);
        Ok(())
    }

    async fn stop(&mut self) -> Result<()> {
        self.cancel_active_download();
        let _ = self.cmd_tx.send(WorkerCmd::Stop);
        Ok(())
    }

    async fn set_volume(&mut self, volume: u8) -> Result<()> {
        let _ = self.cmd_tx.send(WorkerCmd::SetVolume(volume));
        Ok(())
    }

    async fn seek(&mut self, position: Duration, relative: bool) -> Result<f64> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(WorkerCmd::Seek {
                target: position,
                relative,
                reply: reply_tx,
            })
            .map_err(|_| PlayerError::BackendUnavailable("native worker stopped".into()))?;
        let res = tokio::task::spawn_blocking(move || reply_rx.recv())
            .await
            .map_err(|e| PlayerError::Api(e.to_string()))?
            .map_err(|_| PlayerError::BackendUnavailable("native worker dropped reply".into()))?;
        res.map_err(PlayerError::Api)
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn subscribe(&self) -> broadcast::Receiver<BackendEvent> {
        self.events_tx.subscribe()
    }
}
