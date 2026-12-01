pub mod api;
pub mod config;
pub mod crypto;
pub mod error;
pub mod lyric;
pub mod models;
pub mod paths;
pub mod qr;
pub mod search;
pub mod storage;

pub use api::NetEaseApi;
pub use config::Config;
pub use error::{CoreError, Result};
pub use models::*;
pub use paths::AppPaths;
pub use storage::Storage;
