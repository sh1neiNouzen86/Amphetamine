use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::ipc::find_daemon_binary;

const USER_UNIT_NAME: &str = "omarchy-amphetamine.service";

fn autostart_desktop_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("autostart/omarchy-amphetamine.desktop"));
    }
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".config/autostart/omarchy-amphetamine.desktop"))
}

fn user_unit_installed() -> bool {
    if let Some(home) = std::env::var_os("HOME")
        && PathBuf::from(home)
            .join(".config/systemd/user")
            .join(USER_UNIT_NAME)
            .is_file()
    {
        return true;
    }
    PathBuf::from("/usr/lib/systemd/user")
        .join(USER_UNIT_NAME)
        .is_file()
}

/// Applies the `launch_at_login` setting via `systemctl --user` when the user service unit is
/// installed, falling back to an XDG autostart `.desktop` entry.
pub fn apply_launch_at_login(enabled: bool) -> Result<(), String> {
    if user_unit_installed() {
        let action = if enabled { "enable" } else { "disable" };
        let status = Command::new("systemctl")
            .args(["--user", action, USER_UNIT_NAME])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("systemctl --user {action}: {e}"))?;
        if status.success() {
            // Remove any fallback XDG desktop entry so it isn't launched twice.
            if let Some(path) = autostart_desktop_path() {
                let _ = fs::remove_file(path);
            }
            return Ok(());
        }
    }

    let Some(path) = autostart_desktop_path() else {
        return Err("unable to resolve XDG autostart directory".to_string());
    };

    if !enabled {
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("remove autostart entry: {e}"))?;
        }
        return Ok(());
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create autostart dir: {e}"))?;
    }

    let exec_path = find_daemon_binary()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "amphetamined".to_string());

    let content = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Amphetamine Daemon\n\
         Comment=Keep-awake sleep inhibition service for Linux and Omarchy\n\
         Exec={exec_path}\n\
         Terminal=false\n\
         NoDisplay=true\n\
         X-GNOME-Autostart-enabled=true\n"
    );

    fs::write(&path, content).map_err(|e| format!("write autostart entry: {e}"))
}
