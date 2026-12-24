use std::fs;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::settings::SleepBlockMode;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InhibitorStatus {
    pub active: bool,
    pub mode: Option<SleepBlockMode>,
    pub prevent_lid_sleep: bool,
    pub logind_inhibit_pid: Option<u32>,
    pub omarchy_stay_awake_managed: bool,
    pub backend: String,
    pub error: Option<String>,
}

/// Manages Linux sleep inhibition via `systemd-inhibit` plus Omarchy's idle stay-awake state file.
///
/// The spawned `systemd-inhibit` child sets `PR_SET_PDEATHSIG(SIGTERM)` so even an abrupt
/// daemon crash cannot leak a stale sleep lock.
pub struct SleepInhibitor {
    child: Option<Child>,
    active_mode: Option<SleepBlockMode>,
    active_lid: bool,
    omarchy_stay_awake_owned: bool,
    last_error: Option<String>,
}

impl Default for SleepInhibitor {
    fn default() -> Self {
        Self::new()
    }
}

impl SleepInhibitor {
    pub fn new() -> Self {
        let mut inst = Self {
            child: None,
            active_mode: None,
            active_lid: false,
            omarchy_stay_awake_owned: false,
            last_error: None,
        };
        // Clean up any leftover stay-awake file owned by a previously killed daemon instance.
        inst.reclaim_stale_stay_awake();
        inst
    }

    pub fn is_active(&mut self) -> bool {
        self.reap_if_exited();
        self.active_mode.is_some()
    }

    pub fn status(&mut self) -> InhibitorStatus {
        self.reap_if_exited();
        InhibitorStatus {
            active: self.active_mode.is_some(),
            mode: self.active_mode,
            prevent_lid_sleep: self.active_lid,
            logind_inhibit_pid: self.child.as_ref().map(Child::id),
            omarchy_stay_awake_managed: self.omarchy_stay_awake_owned,
            backend: if self.child.is_some() && self.omarchy_stay_awake_owned {
                "systemd-inhibit + omarchy-idle".to_string()
            } else if self.child.is_some() {
                "systemd-inhibit".to_string()
            } else if self.omarchy_stay_awake_owned {
                "omarchy-idle".to_string()
            } else {
                "inactive".to_string()
            },
            error: self.last_error.clone(),
        }
    }

    pub fn sync(&mut self, active: bool, mode: SleepBlockMode, prevent_lid_sleep: bool) {
        self.reap_if_exited();

        if !active {
            self.release();
            return;
        }

        if self.active_mode == Some(mode)
            && self.active_lid == prevent_lid_sleep
            && self.child.is_some()
        {
            return;
        }

        // Release previous lock cleanly before acquiring updated mode.
        self.release();
        self.acquire(mode, prevent_lid_sleep);
    }

    fn acquire(&mut self, mode: SleepBlockMode, prevent_lid_sleep: bool) {
        self.last_error = None;

        let what = match (mode, prevent_lid_sleep) {
            (SleepBlockMode::PreventDisplaySleep, true) => "idle:sleep:handle-lid-switch",
            (SleepBlockMode::PreventDisplaySleep, false) => "idle:sleep",
            (SleepBlockMode::PreventAppSuspension, true) => "sleep:handle-lid-switch",
            (SleepBlockMode::PreventAppSuspension, false) => "sleep",
        };
        let why = match mode {
            SleepBlockMode::PreventDisplaySleep => "Keeping display and system awake",
            SleepBlockMode::PreventAppSuspension => "Preventing system suspend",
        };

        let mut cmd = Command::new("systemd-inhibit");
        cmd.args([
            "--no-ask-password",
            "--what",
            what,
            "--mode=block",
            "--who=Amphetamine",
            "--why",
            why,
            "sleep",
            "infinity",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

        // Ensure kernel terminates the inhibitor child if amphetamined exits unexpectedly.
        unsafe {
            cmd.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }

        match cmd.spawn() {
            Ok(child) => {
                self.child = Some(child);
            }
            Err(err) => {
                self.last_error = Some(format!("systemd-inhibit failed: {err}"));
            }
        }

        // Integrate with Omarchy's idle service (screensaver & lock suppression) only in
        // PreventDisplaySleep mode. Never clobber a user's manual `omarchy-toggle-idle`.
        if mode == SleepBlockMode::PreventDisplaySleep {
            self.acquire_omarchy_stay_awake();
        }

        if self.child.is_some() || self.omarchy_stay_awake_owned {
            self.active_mode = Some(mode);
            self.active_lid = prevent_lid_sleep;
        }
    }

    pub fn release(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.release_omarchy_stay_awake();
        self.active_mode = None;
        self.active_lid = false;
    }

    fn reap_if_exited(&mut self) {
        if let Some(child) = self.child.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            self.child = None;
            if !status.success() {
                self.last_error = Some(format!("systemd-inhibit exited unexpectedly ({status})"));
            }
        }
    }

    fn omarchy_stay_awake_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join(".local/state/omarchy/indicators/stay-awake"))
    }

    fn ownership_marker_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join(".local/state/omarchy-amphetamine/owned-stay-awake"))
    }

    fn reclaim_stale_stay_awake(&mut self) {
        let (Some(marker), Some(stay_awake)) =
            (Self::ownership_marker_path(), Self::omarchy_stay_awake_path())
        else {
            return;
        };
        if marker.exists() {
            let _ = fs::remove_file(&stay_awake);
            let _ = fs::remove_file(&marker);
        }
    }

    fn acquire_omarchy_stay_awake(&mut self) {
        let (Some(stay_awake), Some(marker)) =
            (Self::omarchy_stay_awake_path(), Self::ownership_marker_path())
        else {
            return;
        };

        // Only engage Omarchy idle indicator if Omarchy's state directory already exists (or on Omarchy).
        let Some(indicators_dir) = stay_awake.parent() else {
            return;
        };
        if !indicators_dir.exists() && !PathBuf::from("/usr/share/omarchy").exists() {
            return;
        }

        // If user already turned on manual stay-awake, respect it and don't take ownership.
        if stay_awake.exists() && !marker.exists() {
            self.omarchy_stay_awake_owned = false;
            return;
        }

        if fs::create_dir_all(indicators_dir).is_ok()
            && fs::write(&stay_awake, b"").is_ok()
            && let Some(marker_dir) = marker.parent()
            && fs::create_dir_all(marker_dir).is_ok()
            && fs::write(&marker, format!("{}\n", std::process::id())).is_ok()
        {
            self.omarchy_stay_awake_owned = true;
        }
    }

    fn release_omarchy_stay_awake(&mut self) {
        if !self.omarchy_stay_awake_owned {
            return;
        }
        if let Some(stay_awake) = Self::omarchy_stay_awake_path() {
            let _ = fs::remove_file(stay_awake);
        }
        if let Some(marker) = Self::ownership_marker_path() {
            let _ = fs::remove_file(marker);
        }
        self.omarchy_stay_awake_owned = false;
    }
}

impl Drop for SleepInhibitor {
    fn drop(&mut self) {
        self.release();
    }
}
