use std::time::Duration;

use musicbox_core::AppPaths;
use netease_musicbox_daemon::{MusicboxDaemon, is_daemon_running, send_request};
use serde_json::json;

#[tokio::test]
async fn test_daemon_unix_socket_lifecycle_and_rpc() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::from_root(dir.path());
    let daemon = MusicboxDaemon::new(paths.clone()).unwrap();

    let server_handle = tokio::spawn(async move { daemon.serve().await });

    // Wait for socket readiness
    let mut ready = false;
    for _ in 0..30 {
        if is_daemon_running(&paths).await {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(ready, "daemon socket did not become ready");

    // 1. daemon.ping
    let ping = send_request(&paths, "daemon.ping", json!({}), Duration::from_secs(3))
        .await
        .unwrap();
    assert!(ping.ok);
    assert!(ping.data.unwrap().get("pid").is_some());

    // 2. player.status (stopped, empty queue)
    let status = send_request(&paths, "player.status", json!({}), Duration::from_secs(3))
        .await
        .unwrap();
    assert!(status.ok);
    let st_data = status.data.unwrap();
    assert_eq!(st_data["state"], "stopped");
    assert_eq!(st_data["queue_size"], 0);

    // 3. player.mode + player.volume
    let mode_resp = send_request(
        &paths,
        "player.mode",
        json!({ "mode": "random-loop" }),
        Duration::from_secs(3),
    )
    .await
    .unwrap();
    assert!(mode_resp.ok);
    assert_eq!(mode_resp.data.unwrap()["mode"], "random-loop");

    let vol_resp = send_request(
        &paths,
        "player.volume",
        json!({ "value": 42 }),
        Duration::from_secs(3),
    )
    .await
    .unwrap();
    assert!(vol_resp.ok);
    assert_eq!(vol_resp.data.unwrap()["volume"], 42);

    // 4. unknown method returns structured error
    let bad = send_request(&paths, "no.such.method", json!({}), Duration::from_secs(3))
        .await
        .unwrap();
    assert!(!bad.ok);
    assert_eq!(bad.error.unwrap().error_type, "invalid_args");

    // 5. daemon.shutdown
    let shut = send_request(&paths, "daemon.shutdown", json!({}), Duration::from_secs(3))
        .await
        .unwrap();
    assert!(shut.ok);

    let exit_code = tokio::time::timeout(Duration::from_secs(5), server_handle)
        .await
        .expect("daemon did not exit in time")
        .unwrap();
    assert_eq!(exit_code, 0);
}
