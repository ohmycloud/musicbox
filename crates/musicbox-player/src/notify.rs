use tracing::debug;

/// Sends a non-blocking OS desktop notification safely without shell interpolation.
pub fn send_notification(summary: &str, body: &str) {
    let summary = summary.to_owned();
    let body = body.to_owned();
    std::thread::spawn(move || {
        let mut n = notify_rust::Notification::new();
        n.summary(&summary).body(&body);
        if let Err(e) = n.show() {
            debug!("desktop notification skipped: {e}");
        }
    });
}
