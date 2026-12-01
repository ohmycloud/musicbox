use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use musicbox_core::AppPaths;
use serde_json::{Value, json};
use thiserror::Error;
use tokio::net::UnixStream;
use tokio_util::codec::{Framed, LinesCodec};

use crate::protocol::{RpcRequest, RpcResponse};

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("daemon not running")]
    NotRunning,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("communication error: {0}")]
    Comm(String),
}

pub async fn is_daemon_running(paths: &AppPaths) -> bool {
    if !paths.socket_path.exists() {
        return false;
    }
    tokio::time::timeout(
        Duration::from_secs(1),
        UnixStream::connect(&paths.socket_path),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false)
}

pub async fn send_request(
    paths: &AppPaths,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<RpcResponse, ClientError> {
    let stream = match tokio::time::timeout(timeout, UnixStream::connect(&paths.socket_path)).await
    {
        Ok(Ok(s)) => s,
        Ok(Err(e))
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(ClientError::NotRunning);
        }
        Ok(Err(e)) => return Err(ClientError::Io(e)),
        Err(_) => return Err(ClientError::Comm("connect timeout".into())),
    };

    let mut framed = Framed::new(stream, LinesCodec::new_with_max_length(1 << 20));
    let req = RpcRequest {
        id: json!(1),
        method: method.to_owned(),
        params,
    };
    let payload = serde_json::to_string(&req)?;
    framed
        .send(payload)
        .await
        .map_err(|e| ClientError::Comm(e.to_string()))?;

    let line = match tokio::time::timeout(timeout, framed.next()).await {
        Ok(Some(Ok(l))) => l,
        Ok(Some(Err(e))) => return Err(ClientError::Comm(e.to_string())),
        Ok(None) => return Err(ClientError::NotRunning),
        Err(_) => return Err(ClientError::Comm("response timeout".into())),
    };

    let resp: RpcResponse = serde_json::from_str(&line)?;
    Ok(resp)
}

/// Spawns the background daemon by re-executing the current binary with `daemon __serve`,
/// detaching from the controlling terminal via `setsid`. Safe on macOS/Linux multi-threaded runtimes.
pub async fn spawn_daemon(paths: &AppPaths, timeout: Duration) -> bool {
    if is_daemon_running(paths).await {
        return true;
    }
    let _ = paths.ensure_dirs();
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };

    let mut cmd = Command::new(exe);
    cmd.args(["daemon", "__serve"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid` is async-signal-safe and called immediately before `exec`.
        unsafe {
            cmd.pre_exec(|| {
                let _ = rustix::process::setsid();
                Ok(())
            });
        }
    }

    if cmd.spawn().is_err() {
        return false;
    }

    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if is_daemon_running(paths).await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

pub async fn stop_daemon(paths: &AppPaths, timeout: Duration) -> bool {
    if !is_daemon_running(paths).await {
        return false;
    }
    let _ = send_request(paths, "daemon.shutdown", json!({}), timeout).await;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !is_daemon_running(paths).await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    !is_daemon_running(paths).await
}
