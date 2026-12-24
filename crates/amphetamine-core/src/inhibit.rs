use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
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

/// Manages Linux sleep inhibition via `systemd-inhibit` plus Omarchy's idle stay-awake state.
///
/// The spawned `systemd-inhibit` child sets `PR_SET_PDEATHSIG(SIGTERM)` so even an abrupt
/// daemon crash cannot leak a stale sleep lock.
pub struct SleepInhibitor {
    child: Option<Child>,
    active_mode: Option<SleepBlockMode>,
    active_lid: bool,
    omarchy_stay_awake_managed: bool,
    omarchy_idle_enabled: bool,
    home_override: Option<PathBuf>,
    last_error: Option<String>,
}

impl Default for SleepInhibitor {
    fn default() -> Self {
        Self::new()
    }
}

impl SleepInhibitor {
    pub fn new() -> Self {
        let disabled_by_env = std::env::var_os("AMPHETAMINE_NO_OMARCHY_IDLE")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        Self::with_options(!disabled_by_env, None)
    }

    pub fn with_options(omarchy_idle_enabled: bool, home_override: Option<PathBuf>) -> Self {
        let mut inst = Self {
            child: None,
            active_mode: None,
            active_lid: false,
            omarchy_stay_awake_managed: false,
            omarchy_idle_enabled,
            home_override,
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
            omarchy_stay_awake_managed: self.omarchy_stay_awake_managed,
            backend: if self.child.is_some() && self.omarchy_stay_awake_managed {
                "systemd-inhibit + omarchy-idle".to_string()
            } else if self.child.is_some() {
                "systemd-inhibit".to_string()
            } else if self.omarchy_stay_awake_managed {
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

    /// Explicitly restores normal system sleep and Omarchy idle state, even if `stay-awake`
    /// existed before Amphetamine was activated.
    pub fn force_restore_normal(&mut self) {
        self.release_inner(true);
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
        // PreventDisplaySleep mode. When switching to PreventAppSuspension, explicitly allow idle.
        if mode == SleepBlockMode::PreventDisplaySleep {
            self.acquire_omarchy_stay_awake();
        } else {
            self.release_omarchy_stay_awake(false);
        }

        if self.child.is_some() || self.omarchy_stay_awake_managed {
            self.active_mode = Some(mode);
            self.active_lid = prevent_lid_sleep;
        }
    }

    pub fn release(&mut self) {
        self.release_inner(false);
    }

    fn release_inner(&mut self, force_clear_idle: bool) {
        let was_active = self.active_mode.is_some() || self.child.is_some();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.release_omarchy_stay_awake(force_clear_idle || was_active);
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

    fn home_dir(&self) -> Option<PathBuf> {
        self.home_override
            .clone()
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
    }

    fn omarchy_stay_awake_path(&self) -> Option<PathBuf> {
        Some(self.home_dir()?.join(".local/state/omarchy/indicators/stay-awake"))
    }

    fn ownership_marker_path(&self) -> Option<PathBuf> {
        Some(self.home_dir()?.join(".local/state/omarchy-amphetamine/owned-stay-awake"))
    }

    fn omarchy_present(&self, stay_awake: &Path) -> bool {
        if !self.omarchy_idle_enabled {
            return false;
        }
        if self.home_override.is_some() {
            return stay_awake.parent().is_some_and(Path::exists);
        }
        stay_awake.parent().is_some_and(Path::exists) || Path::new("/usr/share/omarchy").exists()
    }

    fn sync_omarchy_shell_idle(&self, allow_idle: bool) {
        // Avoid invoking real host IPC during isolated unit tests with home_override.
        if !self.omarchy_idle_enabled || self.home_override.is_some() {
            return;
        }
        let subcmd = if allow_idle { "enable" } else { "disable" };
        let _ = Command::new("omarchy-shell")
            .args(["idle", subcmd])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    fn reclaim_stale_stay_awake(&mut self) {
        if !self.omarchy_idle_enabled {
            return;
        }
        let (Some(marker), Some(stay_awake)) =
            (self.ownership_marker_path(), self.omarchy_stay_awake_path())
        else {
            return;
        };
        if marker.exists() {
            let _ = fs::remove_file(&stay_awake);
            let _ = fs::remove_file(&marker);
            self.sync_omarchy_shell_idle(true);
        }
    }

    fn acquire_omarchy_stay_awake(&mut self) {
        let (Some(stay_awake), Some(marker)) =
            (self.omarchy_stay_awake_path(), self.ownership_marker_path())
        else {
            return;
        };

        if !self.omarchy_present(&stay_awake) {
            return;
        }

        let Some(indicators_dir) = stay_awake.parent() else {
            return;
        };

        // Always take management when Amphetamine activates display keep-awake, even if
        // `stay-awake` already existed, so turning Amphetamine off restores normal idle.
        if fs::create_dir_all(indicators_dir).is_ok()
            && fs::write(&stay_awake, b"").is_ok()
            && let Some(marker_dir) = marker.parent()
            && fs::create_dir_all(marker_dir).is_ok()
            && fs::write(&marker, format!("{}\n", std::process::id())).is_ok()
        {
            self.omarchy_stay_awake_managed = true;
            self.sync_omarchy_shell_idle(false);
        }
    }

    fn release_omarchy_stay_awake(&mut self, clear_if_present: bool) {
        if !self.omarchy_idle_enabled {
            self.omarchy_stay_awake_managed = false;
            return;
        }

        let stay_awake = self.omarchy_stay_awake_path();
        let marker = self.ownership_marker_path();

        let should_clear = self.omarchy_stay_awake_managed
            || marker.as_ref().is_some_and(|p| p.exists())
            || (clear_if_present && stay_awake.as_ref().is_some_and(|p| p.exists()));

        if !should_clear {
            return;
        }

        if let Some(p) = stay_awake {
            let _ = fs::remove_file(p);
        }
        if let Some(p) = marker {
            let _ = fs::remove_file(p);
        }
        self.omarchy_stay_awake_managed = false;
        self.sync_omarchy_shell_idle(true);
    }
}

impl Drop for SleepInhibitor {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_omarchy_stay_awake_even_when_preexisting() {
        let dir = std::env::temp_dir().join(format!(
            "amphetamine-inhibit-test-{}",
            std::process::id()
        ));
        let indicators = dir.join(".local/state/omarchy/indicators");
        fs::create_dir_all(&indicators).unwrap();
        let stay_awake = indicators.join("stay-awake");
        let marker = dir.join(".local/state/omarchy-amphetamine/owned-stay-awake");

        // Pre-existing stay-awake file before Amphetamine turns on.
        fs::write(&stay_awake, b"").unwrap();
        assert!(stay_awake.exists());

        let mut inh = SleepInhibitor::with_options(true, Some(dir.clone()));
        // Startup without owned marker leaves pre-existing file alone.
        assert!(stay_awake.exists());

        // Activating display keep-awake takes management and writes marker.
        inh.acquire_omarchy_stay_awake();
        assert!(inh.omarchy_stay_awake_managed);
        assert!(stay_awake.exists());
        assert!(marker.exists());

        // Turning off clears both stay-awake and marker so normal idle resumes.
        inh.force_restore_normal();
        assert!(!inh.omarchy_stay_awake_managed);
        assert!(!stay_awake.exists());
        assert!(!marker.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
