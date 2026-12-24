use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::battery::BatteryMonitorStatus;
use crate::inhibit::InhibitorStatus;
use crate::session::SessionStatus;
use crate::settings::{AppSettings, SettingsPatch};

pub const MAX_IPC_LINE_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum IpcRequest {
    Status,
    Subscribe,
    Toggle,
    SetPreventSleep { enabled: bool },
    StartSession { duration_minutes: Option<u32> },
    ExtendSession { additional_minutes: u32 },
    CancelSession,
    UpdateSettings { patch: SettingsPatch },
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonSnapshot {
    pub version: String,
    pub pid: u32,
    pub uptime_seconds: u64,
    pub effective_active: bool,
    pub settings: AppSettings,
    pub session: SessionStatus,
    pub inhibitor: InhibitorStatus,
    pub battery: BatteryMonitorStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected_keys: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<DaemonSnapshot>,
}

impl IpcResponse {
    pub fn ok_snapshot(snapshot: DaemonSnapshot) -> Self {
        Self {
            ok: true,
            error: None,
            rejected_keys: Vec::new(),
            snapshot: Some(snapshot),
        }
    }

    pub fn ok_with_rejected(snapshot: DaemonSnapshot, rejected_keys: Vec<String>) -> Self {
        Self {
            ok: true,
            error: None,
            rejected_keys,
            snapshot: Some(snapshot),
        }
    }

    pub fn err(msg: impl Into<String>, snapshot: Option<DaemonSnapshot>) -> Self {
        Self {
            ok: false,
            error: Some(msg.into()),
            rejected_keys: Vec::new(),
            snapshot,
        }
    }
}

pub fn default_socket_path() -> PathBuf {
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
        && !runtime.is_empty()
    {
        return PathBuf::from(runtime).join("omarchy-amphetamine.sock");
    }
    let uid = unsafe { libc::geteuid() };
    PathBuf::from(format!("/tmp/omarchy-amphetamine-{uid}.sock"))
}

pub fn send_request(socket_path: &Path, req: &IpcRequest) -> Result<IpcResponse, String> {
    let mut stream = UnixStream::connect(socket_path)
        .map_err(|e| format!("connect {}: {e}", socket_path.display()))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| format!("set read timeout: {e}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| format!("set write timeout: {e}"))?;

    let mut payload = serde_json::to_string(req).map_err(|e| format!("encode request: {e}"))?;
    payload.push('\n');
    stream
        .write_all(payload.as_bytes())
        .map_err(|e| format!("write request: {e}"))?;
    let _ = stream.flush();

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("read response: {e}"))?;
    if line.trim().is_empty() {
        return Err("empty response from amphetamined".to_string());
    }
    serde_json::from_str::<IpcResponse>(line.trim()).map_err(|e| format!("decode response: {e}"))
}

/// Discovers `amphetamined` near the current executable, on `PATH`, or in `~/.local/bin`.
pub fn find_daemon_binary() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("amphetamined");
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("amphetamined");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let local = PathBuf::from(home).join(".local/bin/amphetamined");
        if local.is_file() {
            return Some(local);
        }
    }
    None
}

/// Ensures `amphetamined` is reachable on `socket_path` (spawning it detached if needed),
/// then sends the IPC request.
pub fn ensure_daemon_and_send(socket_path: &Path, req: &IpcRequest) -> Result<IpcResponse, String> {
    if let Ok(resp) = send_request(socket_path, req) {
        return Ok(resp);
    }

    // Never auto-spawn a daemon just to quit it.
    if matches!(req, IpcRequest::Quit) {
        return Err("amphetamined is not running".to_string());
    }

    let daemon_bin = find_daemon_binary().ok_or_else(|| {
        "amphetamined binary not found on PATH, ~/.local/bin, or beside executable".to_string()
    })?;

    let mut cmd = Command::new(&daemon_bin);
    cmd.arg("--socket")
        .arg(socket_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    cmd.spawn()
        .map_err(|e| format!("spawn {}: {e}", daemon_bin.display()))?;

    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(50));
        if let Ok(resp) = send_request(socket_path, req) {
            return Ok(resp);
        }
    }

    Err(format!(
        "timed out waiting for amphetamined on {}",
        socket_path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_and_deserializes_requests() {
        let req = IpcRequest::StartSession {
            duration_minutes: Some(45),
        };
        let json = serde_json::to_string(&req).unwrap();
        let parsed: IpcRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, req);

        let patch_req = IpcRequest::UpdateSettings {
            patch: SettingsPatch {
                default_session_duration: Some(None),
                battery_threshold: Some(15),
                ..Default::default()
            },
        };
        let json2 = serde_json::to_string(&patch_req).unwrap();
        let parsed2: IpcRequest = serde_json::from_str(&json2).unwrap();
        assert_eq!(parsed2, patch_req);
    }
}
