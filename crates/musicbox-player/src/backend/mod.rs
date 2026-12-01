pub mod mpg123;
pub mod mpv;
pub mod native;

use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::broadcast;

use crate::error::Result;

#[derive(Debug, Clone)]
pub struct TrackSource {
    pub url_or_path: String,
    pub is_local_file: bool,
    pub duration_secs: u64,
    pub token: u64,
}

#[derive(Debug, Clone)]
pub enum BackendEvent {
    Progress {
        token: u64,
        position_secs: f64,
        duration_secs: u64,
    },
    AudioQuality {
        token: u64,
        label: String,
    },
    Eof {
        token: u64,
        played_secs: f64,
    },
    Error {
        token: u64,
        message: String,
    },
}

#[async_trait]
pub trait AudioBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn supports_seek(&self) -> bool;
    async fn play(&mut self, source: TrackSource, initial_volume: u8) -> Result<()>;
    async fn pause(&mut self) -> Result<()>;
    async fn resume(&mut self) -> Result<()>;
    async fn stop(&mut self) -> Result<()>;
    async fn set_volume(&mut self, volume: u8) -> Result<()>;
    async fn seek(&mut self, position: Duration, relative: bool) -> Result<f64>;
    fn is_alive(&self) -> bool;
    fn subscribe(&self) -> broadcast::Receiver<BackendEvent>;
}
