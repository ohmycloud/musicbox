use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use musicbox_core::{AppPaths, Config, NetEaseApi, PlayMode, Storage};
use musicbox_player::{PlayerEngine, PlayerError};
use serde_json::{Value, json};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Notify;
use tokio_util::codec::{Framed, LinesCodec};
use tracing::{error, info, warn};

use crate::lock::InstanceLock;
use crate::protocol::{RpcError, RpcRequest, RpcResponse};

pub struct MusicboxDaemon {
    paths: AppPaths,
    engine: PlayerEngine,
    shutdown: Arc<Notify>,
}

impl MusicboxDaemon {
    pub fn new(paths: AppPaths) -> musicbox_core::Result<Self> {
        paths.ensure_dirs()?;
        let config = Config::load(&paths)?;
        let storage = Storage::load(&paths)?;
        let api = NetEaseApi::new(paths.clone(), config.clone())?;
        let engine = PlayerEngine::new(api, storage, config);
        Ok(Self {
            paths,
            engine,
            shutdown: Arc::new(Notify::new()),
        })
    }

    /// Runs the Unix socket RPC server until shutdown. Returns process exit code.
    pub async fn serve(self) -> i32 {
        let Some(_lock) = InstanceLock::try_acquire(&self.paths.lock_path) else {
            warn!("failed to acquire daemon lock at {:?}", self.paths.lock_path);
            return 4;
        };

        let _ = std::fs::remove_file(&self.paths.socket_path);
        let listener = match UnixListener::bind(&self.paths.socket_path) {
            Ok(l) => l,
            Err(e) => {
                error!("failed to bind {:?}: {e}", self.paths.socket_path);
                return 1;
            }
        };

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(
                &self.paths.socket_path,
                std::fs::Permissions::from_mode(0o600),
            );
        }

        info!("musicboxd listening on {}", self.paths.socket_path.display());

        let shutdown_signal = self.shutdown.clone();
        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        let mut sigint =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).ok();

        loop {
            tokio::select! {
                _ = shutdown_signal.notified() => {
                    info!("daemon shutdown requested via RPC");
                    break;
                }
                _ = async {
                    if let Some(ref mut s) = sigterm {
                        s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    info!("daemon received SIGTERM");
                    break;
                }
                _ = async {
                    if let Some(ref mut s) = sigint {
                        s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    info!("daemon received SIGINT");
                    break;
                }
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => {
                            let engine = self.engine.clone();
                            let shutdown = self.shutdown.clone();
                            tokio::spawn(async move {
                                handle_connection(stream, engine, shutdown).await;
                            });
                        }
                        Err(e) => {
                            warn!("unix listener accept error: {e}");
                        }
                    }
                }
            }
        }

        let _ = self.engine.stop().await;
        self.engine.save_storage().await;
        let _ = std::fs::remove_file(&self.paths.socket_path);
        0
    }
}

async fn handle_connection(stream: UnixStream, engine: PlayerEngine, shutdown: Arc<Notify>) {
    let mut framed = Framed::new(stream, LinesCodec::new_with_max_length(1 << 20));
    let line_opt = tokio::time::timeout(Duration::from_secs(10), framed.next()).await;
    let Ok(Some(Ok(line))) = line_opt else {
        return;
    };

    let req: RpcRequest = match serde_json::from_str(&line) {
        Ok(r) => r,
        Err(e) => {
            let resp = RpcResponse::err(
                Value::Null,
                "invalid_args",
                format!("JSON 解析失败: {e}"),
                None,
            );
            let _ = framed
                .send(serde_json::to_string(&resp).unwrap_or_default())
                .await;
            return;
        }
    };

    let id = req.id.clone();
    let resp = match dispatch(&req.method, &req.params, &engine, &shutdown).await {
        Ok(data) => RpcResponse::ok(id, data),
        Err(err) => RpcResponse {
            id,
            ok: false,
            data: None,
            error: Some(err),
        },
    };

    if let Ok(encoded) = serde_json::to_string(&resp) {
        let _ = framed.send(encoded).await;
    }
}

fn map_player_err(e: PlayerError) -> RpcError {
    match e {
        PlayerError::NotSupported(msg) => RpcError {
            error_type: "not_supported".into(),
            message: msg,
            hint: Some("将 player_backend 配置为 native 或 mpv，或播放无损以自动切换".into()),
        },
        PlayerError::EmptyQueue => RpcError {
            error_type: "invalid_args".into(),
            message: "播放队列为空".into(),
            hint: Some("musicbox play --id <songid> 或 --playlist <id>".into()),
        },
        PlayerError::NoActiveTrack => RpcError {
            error_type: "invalid_args".into(),
            message: "当前没有正在播放的歌曲".into(),
            hint: None,
        },
        PlayerError::InvalidIndex(idx) => RpcError {
            error_type: "invalid_args".into(),
            message: format!("索引 {idx} 超出范围"),
            hint: None,
        },
        PlayerError::Api(msg) | PlayerError::BackendUnavailable(msg) => RpcError {
            error_type: "api_error".into(),
            message: msg,
            hint: None,
        },
        other => RpcError {
            error_type: "internal_error".into(),
            message: other.to_string(),
            hint: None,
        },
    }
}

async fn dispatch(
    method: &str,
    params: &Value,
    engine: &PlayerEngine,
    shutdown: &Arc<Notify>,
) -> Result<Value, RpcError> {
    let result = match method {
        "daemon.ping" => Ok(json!({ "pid": std::process::id() })),
        "daemon.shutdown" => {
            shutdown.notify_waiters();
            Ok(json!({ "stopped": true }))
        }
        "player.status" => Ok(serde_json::to_value(engine.status().await).unwrap_or(Value::Null)),
        "player.play" => {
            if let Some(playlist) = params.get("playlist").and_then(Value::as_u64) {
                engine
                    .play_playlist(playlist)
                    .await
                    .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
                    .map_err(map_player_err)
            } else if let Some(id) = params.get("id").and_then(Value::as_u64) {
                engine
                    .play_song_id(id)
                    .await
                    .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
                    .map_err(map_player_err)
            } else if let Some(index) = params.get("index").and_then(Value::as_u64) {
                engine
                    .play_index(index as usize)
                    .await
                    .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
                    .map_err(map_player_err)
            } else {
                engine
                    .play_or_resume()
                    .await
                    .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
                    .map_err(map_player_err)
            }
        }
        "player.pause" => engine
            .pause()
            .await
            .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
            .map_err(map_player_err),
        "player.resume" => engine
            .resume()
            .await
            .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
            .map_err(map_player_err),
        "player.toggle" => engine
            .toggle()
            .await
            .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
            .map_err(map_player_err),
        "player.stop" => engine
            .stop()
            .await
            .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
            .map_err(map_player_err),
        "player.next" => {
            let n = params.get("n").and_then(Value::as_u64).unwrap_or(1).max(1) as usize;
            engine
                .next(n)
                .await
                .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
                .map_err(map_player_err)
        }
        "player.prev" => {
            let n = params.get("n").and_then(Value::as_u64).unwrap_or(1).max(1) as usize;
            engine
                .prev(n)
                .await
                .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
                .map_err(map_player_err)
        }
        "player.volume" => {
            if let Some(delta) = params.get("delta").and_then(Value::as_i64) {
                engine
                    .tune_volume(delta as i32)
                    .await
                    .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
                    .map_err(map_player_err)
            } else if let Some(val) = params.get("value").and_then(Value::as_i64) {
                engine
                    .set_volume(val as i32)
                    .await
                    .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
                    .map_err(map_player_err)
            } else {
                Err(RpcError {
                    error_type: "invalid_args".into(),
                    message: "缺少音量值".into(),
                    hint: None,
                })
            }
        }
        "player.mode" => {
            let name = params.get("mode").and_then(Value::as_str).unwrap_or("");
            let Some(mode) = PlayMode::parse(name) else {
                return Err(RpcError {
                    error_type: "invalid_args".into(),
                    message: format!("未知播放模式: {name}"),
                    hint: Some("ordered|ordered-loop|single-loop|random|random-loop".into()),
                });
            };
            engine
                .set_mode(mode)
                .await
                .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
                .map_err(map_player_err)
        }
        "player.seek" => {
            let seconds = params.get("seconds").and_then(Value::as_i64).unwrap_or(0);
            let relative = params
                .get("relative")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            engine
                .seek(seconds, relative)
                .await
                .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
                .map_err(map_player_err)
        }
        "player.lyrics" => {
            let (song_id, name, lyric, tlyric) =
                engine.current_lyrics().await.map_err(map_player_err)?;
            Ok(json!({
                "song_id": song_id,
                "name": name,
                "lyric": lyric,
                "tlyric": tlyric,
            }))
        }
        "queue.list" => Ok(serde_json::to_value(engine.queue_list().await).unwrap_or(Value::Null)),
        "queue.add" => {
            let ids: Vec<u64> = params
                .get("ids")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_u64).collect())
                .unwrap_or_default();
            if ids.is_empty() {
                return Err(RpcError {
                    error_type: "invalid_args".into(),
                    message: "缺少要添加的歌曲 ID".into(),
                    hint: None,
                });
            }
            let songs = engine.api().dig_songs_by_ids(&ids).await;
            if songs.is_empty() {
                return Err(RpcError {
                    error_type: "api_error".into(),
                    message: "无法获取这些歌曲的信息".into(),
                    hint: None,
                });
            }
            engine.append_songs(songs).await;
            Ok(serde_json::to_value(engine.queue_list().await).unwrap_or(Value::Null))
        }
        "queue.play" => {
            let Some(index) = params.get("index").and_then(Value::as_u64) else {
                return Err(RpcError {
                    error_type: "invalid_args".into(),
                    message: "缺少队列索引".into(),
                    hint: None,
                });
            };
            engine
                .play_index(index as usize)
                .await
                .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
                .map_err(map_player_err)
        }
        "queue.clear" => Ok(serde_json::to_value(engine.queue_clear().await).unwrap_or(Value::Null)),
        other => Err(RpcError {
            error_type: "invalid_args".into(),
            message: format!("未知方法: {other}"),
            hint: None,
        }),
    };

    if !matches!(method, "player.status" | "queue.list" | "daemon.ping") {
        engine.save_storage().await;
    }
    result
}
