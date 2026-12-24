use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::session::MAX_SESSION_DURATION_MINUTES;

pub const DEFAULT_SHORTCUT: &str = "Super+Shift+A";
pub const MAX_QUICK_DURATIONS: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SleepBlockMode {
    #[default]
    PreventDisplaySleep,
    PreventAppSuspension,
}

impl SleepBlockMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::PreventDisplaySleep => "Keep display awake",
            Self::PreventAppSuspension => "Allow display sleep",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::PreventDisplaySleep => {
                "Prevents display dimming, idle lock, screensaver, and system sleep."
            }
            Self::PreventAppSuspension => {
                "Allows the display to turn off and lock while preventing system suspend."
            }
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PreventDisplaySleep => "prevent-display-sleep",
            Self::PreventAppSuspension => "prevent-app-suspension",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "prevent-display-sleep" | "display" | "full" => Some(Self::PreventDisplaySleep),
            "prevent-app-suspension" | "system" | "allow-display-sleep" => {
                Some(Self::PreventAppSuspension)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default)]
    pub launch_at_login: bool,
    #[serde(default)]
    pub prevent_sleep: bool,
    #[serde(default)]
    pub default_session_duration: Option<u32>,
    #[serde(default = "default_quick_session_durations")]
    pub quick_session_durations: Vec<u32>,
    #[serde(default)]
    pub battery_threshold: u8,
    #[serde(default)]
    pub shortcut: String,
    #[serde(default)]
    pub sleep_block_mode: SleepBlockMode,
    #[serde(default)]
    pub prevent_lid_sleep: bool,
}

pub fn default_quick_session_durations() -> Vec<u32> {
    vec![15, 30, 60, 120]
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            launch_at_login: false,
            prevent_sleep: false,
            default_session_duration: None,
            quick_session_durations: default_quick_session_durations(),
            battery_threshold: 0,
            shortcut: String::new(),
            sleep_block_mode: SleepBlockMode::PreventDisplaySleep,
            prevent_lid_sleep: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPatch {
    pub launch_at_login: Option<bool>,
    pub prevent_sleep: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub default_session_duration: Option<Option<u32>>,
    pub quick_session_durations: Option<Vec<u32>>,
    pub battery_threshold: Option<u8>,
    pub shortcut: Option<String>,
    pub sleep_block_mode: Option<SleepBlockMode>,
    pub prevent_lid_sleep: Option<bool>,
}

fn deserialize_double_option<'de, D>(deserializer: D) -> Result<Option<Option<u32>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<u32>::deserialize(deserializer)?))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeResult {
    pub settings: AppSettings,
    pub rejected_keys: Vec<String>,
}

pub fn is_valid_duration(minutes: u32) -> bool {
    (1..=MAX_SESSION_DURATION_MINUTES).contains(&minutes)
}

pub fn is_valid_quick_durations(values: &[u32]) -> bool {
    if values.is_empty() || values.len() > MAX_QUICK_DURATIONS {
        return false;
    }
    let mut seen = HashSet::with_capacity(values.len());
    values
        .iter()
        .all(|&m| is_valid_duration(m) && seen.insert(m))
}

pub fn is_valid_battery_threshold(threshold: u8) -> bool {
    threshold <= 100
}

const VALID_MODIFIERS: &[&str] = &[
    "Cmd",
    "Command",
    "CommandOrControl",
    "CmdOrCtrl",
    "Ctrl",
    "Control",
    "Option",
    "Alt",
    "Shift",
    "Super",
];

pub fn is_valid_shortcut_setting(shortcut: &str) -> bool {
    if shortcut.is_empty() {
        return true;
    }
    let parts: Vec<&str> = shortcut.split('+').map(str::trim).collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
        return false;
    }
    let has_modifier = parts.iter().any(|p| VALID_MODIFIERS.contains(p));
    let non_modifiers: Vec<&&str> = parts
        .iter()
        .filter(|p| !VALID_MODIFIERS.contains(p))
        .collect();
    if !has_modifier || non_modifiers.is_empty() {
        return false;
    }
    if shortcut.eq_ignore_ascii_case("Alt+F4") {
        return false;
    }
    if parts.len() == 2 {
        let m = parts[0];
        let k = parts[1];
        if matches!(m, "Cmd" | "Command" | "CommandOrControl" | "CmdOrCtrl")
            && (k.eq_ignore_ascii_case("Q")
                || k.eq_ignore_ascii_case("W")
                || k.eq_ignore_ascii_case("Tab")
                || k.eq_ignore_ascii_case("Space"))
        {
            return false;
        }
    }
    true
}

impl AppSettings {
    pub fn config_path() -> Option<PathBuf> {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
            && !xdg.is_empty()
        {
            return Some(PathBuf::from(xdg).join("omarchy-amphetamine/settings.json"));
        }
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".config/omarchy-amphetamine/settings.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw_text) = fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&raw_text) else {
            return Self::default();
        };
        if let Some(obj) = val.as_object_mut() {
            // Migrate legacy pre-split `sessionDuration` key if present.
            if !obj.contains_key("defaultSessionDuration")
                && let Some(legacy) = obj.remove("sessionDuration")
            {
                obj.insert("defaultSessionDuration".to_string(), legacy);
            }
        }
        let parsed: Self = serde_json::from_value(val).unwrap_or_default();
        parsed.sanitized()
    }

    pub fn sanitized(mut self) -> Self {
        if let Some(m) = self.default_session_duration
            && !is_valid_duration(m)
        {
            self.default_session_duration = None;
        }
        if !is_valid_quick_durations(&self.quick_session_durations) {
            self.quick_session_durations = default_quick_session_durations();
        }
        if !is_valid_battery_threshold(self.battery_threshold) {
            self.battery_threshold = 0;
        }
        if !is_valid_shortcut_setting(&self.shortcut) {
            self.shortcut.clear();
        }
        self
    }

    pub fn apply_patch(&self, patch: &SettingsPatch) -> MergeResult {
        let mut next = self.clone();
        let mut rejected = Vec::new();

        if let Some(v) = patch.launch_at_login {
            next.launch_at_login = v;
        }
        if let Some(v) = patch.prevent_sleep {
            next.prevent_sleep = v;
        }
        if let Some(v) = patch.default_session_duration {
            match v {
                None => next.default_session_duration = None,
                Some(m) if is_valid_duration(m) => next.default_session_duration = Some(m),
                Some(_) => rejected.push("defaultSessionDuration".to_string()),
            }
        }
        if let Some(ref v) = patch.quick_session_durations {
            if is_valid_quick_durations(v) {
                next.quick_session_durations = v.clone();
            } else {
                rejected.push("quickSessionDurations".to_string());
            }
        }
        if let Some(v) = patch.battery_threshold {
            if is_valid_battery_threshold(v) {
                next.battery_threshold = v;
            } else {
                rejected.push("batteryThreshold".to_string());
            }
        }
        if let Some(ref v) = patch.shortcut {
            if is_valid_shortcut_setting(v) {
                next.shortcut = v.clone();
            } else {
                rejected.push("shortcut".to_string());
            }
        }
        if let Some(v) = patch.sleep_block_mode {
            next.sleep_block_mode = v;
        }
        if let Some(v) = patch.prevent_lid_sleep {
            next.prevent_lid_sleep = v;
        }

        MergeResult {
            settings: next,
            rejected_keys: rejected,
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = Self::config_path() else {
            return Err("unable to resolve configuration directory".to_string());
        };
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create config dir: {e}"))?;
        }
        let body =
            serde_json::to_string_pretty(self).map_err(|e| format!("serialize settings: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, body).map_err(|e| format!("write temp settings: {e}"))?;
        fs::rename(&tmp, path).map_err(|e| format!("commit settings: {e}"))
    }

    pub fn effective_shortcut(&self) -> &str {
        if self.shortcut.is_empty() {
            DEFAULT_SHORTCUT
        } else {
            &self.shortcut
        }
    }
}

pub fn parse_quick_durations_csv(input: &str) -> Result<Vec<u32>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Provide 1 to 6 durations in minutes (e.g. 15, 30, 60, 120).".to_string());
    }
    let mut values = Vec::new();
    for part in trimmed.split(',') {
        let p = part.trim();
        let n = p
            .parse::<u32>()
            .map_err(|_| format!("Invalid duration '{p}' — enter whole minutes (1–1440)."))?;
        values.push(n);
    }
    if !is_valid_quick_durations(&values) {
        return Err("Use 1 to 6 unique durations between 1 and 1440 minutes.".to_string());
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_upstream_spec() {
        let s = AppSettings::default();
        assert!(!s.launch_at_login);
        assert!(!s.prevent_sleep);
        assert_eq!(s.default_session_duration, None);
        assert_eq!(s.quick_session_durations, vec![15, 30, 60, 120]);
        assert_eq!(s.battery_threshold, 0);
        assert_eq!(s.shortcut, "");
        assert_eq!(s.sleep_block_mode, SleepBlockMode::PreventDisplaySleep);
        assert!(!s.prevent_lid_sleep);
    }

    #[test]
    fn validates_quick_durations() {
        assert!(is_valid_quick_durations(&[15, 30, 60, 120]));
        assert!(!is_valid_quick_durations(&[]));
        assert!(!is_valid_quick_durations(&[15, 15]));
        assert!(!is_valid_quick_durations(&[0, 30]));
        assert!(!is_valid_quick_durations(&[1441]));
        assert!(!is_valid_quick_durations(&[1, 2, 3, 4, 5, 6, 7]));
    }

    #[test]
    fn validates_shortcuts_and_rejects_reserved() {
        assert!(is_valid_shortcut_setting(""));
        assert!(is_valid_shortcut_setting("Super+Shift+A"));
        assert!(is_valid_shortcut_setting("Ctrl+Shift+A"));
        assert!(!is_valid_shortcut_setting("A"));
        assert!(!is_valid_shortcut_setting("Ctrl+Shift"));
        assert!(!is_valid_shortcut_setting("Alt+F4"));
        assert!(!is_valid_shortcut_setting("CommandOrControl+Q"));
    }

    #[test]
    fn patch_rejects_invalid_fields_without_corrupting_valid_ones() {
        let base = AppSettings::default();
        let patch = SettingsPatch {
            prevent_sleep: Some(true),
            battery_threshold: Some(150),
            default_session_duration: Some(Some(2000)),
            quick_session_durations: Some(vec![10, 10]),
            shortcut: Some("Alt+F4".to_string()),
            ..Default::default()
        };
        let res = base.apply_patch(&patch);
        assert!(res.settings.prevent_sleep);
        assert_eq!(res.settings.battery_threshold, 0);
        assert_eq!(res.settings.default_session_duration, None);
        assert_eq!(res.settings.quick_session_durations, vec![15, 30, 60, 120]);
        assert_eq!(res.settings.shortcut, "");
        assert_eq!(res.rejected_keys.len(), 4);
    }

    #[test]
    fn atomic_save_and_reload_roundtrips() {
        let dir = std::env::temp_dir().join(format!(
            "amphetamine-settings-test-{}",
            std::process::id()
        ));
        let path = dir.join("settings.json");
        let s = AppSettings {
            launch_at_login: true,
            prevent_sleep: true,
            default_session_duration: Some(60),
            quick_session_durations: vec![15, 45, 90],
            battery_threshold: 20,
            shortcut: "Super+Shift+K".to_string(),
            sleep_block_mode: SleepBlockMode::PreventAppSuspension,
            prevent_lid_sleep: true,
        };
        s.save_to(&path).unwrap();
        let loaded = AppSettings::load_from(&path);
        assert_eq!(loaded, s);
        let _ = fs::remove_dir_all(&dir);
    }
}
