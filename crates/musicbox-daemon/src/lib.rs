pub mod client;
pub mod lock;
pub mod protocol;
pub mod server;

pub use client::{ClientError, is_daemon_running, send_request, spawn_daemon, stop_daemon};
pub use lock::InstanceLock;
pub use protocol::{RpcError, RpcRequest, RpcResponse};
pub use server::MusicboxDaemon;
