pub mod autostart;
pub mod battery;
pub mod inhibit;
pub mod ipc;
pub mod notify;
pub mod session;
pub mod settings;
pub mod theme;

use std::time::{SystemTime, UNIX_EPOCH};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
