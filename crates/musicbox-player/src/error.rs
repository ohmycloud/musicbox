use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlayerError {
    #[error("audio backend unavailable: {0}")]
    BackendUnavailable(String),

    #[error("operation not supported: {0}")]
    NotSupported(String),

    #[error("no active track")]
    NoActiveTrack,

    #[error("playback queue is empty")]
    EmptyQueue,

    #[error("queue index out of range: {0}")]
    InvalidIndex(usize),

    #[error("API error: {0}")]
    Api(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("core error: {0}")]
    Core(#[from] musicbox_core::CoreError),
}

pub type Result<T> = std::result::Result<T, PlayerError>;
