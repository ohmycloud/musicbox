use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("crypto error: {0}")]
    Crypto(String),

    #[error("API error: {0}")]
    Api(String),

    #[error("invalid argument: {0}")]
    InvalidArgs(String),

    #[error("not logged in")]
    NotLoggedIn,

    #[error("unsupported quality: {0}")]
    UnsupportedQuality(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;
