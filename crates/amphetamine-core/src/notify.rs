use std::process::{Command, Stdio};

/// Sends a desktop notification using Omarchy's helper when available, falling back to `notify-send`.
pub fn send_notification(title: &str, body: &str) {
    let omarchy_ok = Command::new("omarchy-notification-send")
        .arg(title)
        .arg(body)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());

    if omarchy_ok {
        return;
    }

    let _ = Command::new("notify-send")
        .arg("--app-name=Amphetamine")
        .arg(title)
        .arg(body)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}
