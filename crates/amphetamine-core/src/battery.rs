use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatterySample {
    pub percent: u8,
    pub sampled_at_unix_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatteryReading {
    pub present: bool,
    pub supply_name: Option<String>,
    pub percent: Option<u8>,
    pub on_battery: bool,
    pub status_text: String,
    pub power_watts: Option<f64>,
}

impl Default for BatteryReading {
    fn default() -> Self {
        Self {
            present: false,
            supply_name: None,
            percent: None,
            on_battery: false,
            status_text: "No battery".to_string(),
            power_watts: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BatteryMonitorKind {
    Disabled,
    Inactive,
    AcPower,
    Sample,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatteryMonitorStatus {
    pub state: BatteryMonitorKind,
    pub current: Option<BatterySample>,
    pub last_sample: Option<BatterySample>,
    pub on_battery: bool,
    pub hardware_percent: Option<u8>,
    pub hardware_status: String,
}

impl Default for BatteryMonitorStatus {
    fn default() -> Self {
        Self {
            state: BatteryMonitorKind::Disabled,
            current: None,
            last_sample: None,
            on_battery: false,
            hardware_percent: None,
            hardware_status: "Unknown".to_string(),
        }
    }
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn read_i64(path: &Path) -> Option<i64> {
    read_trimmed(path)?.parse::<i64>().ok()
}

/// Reads live battery and AC state directly from Linux `/sys/class/power_supply`.
/// Prefers Apple Silicon `macsmc-battery` when present and ignores peripheral `Device` batteries.
pub fn read_system_battery() -> BatteryReading {
    read_system_battery_from(Path::new("/sys/class/power_supply"))
}

pub fn read_system_battery_from(root: &Path) -> BatteryReading {
    let Ok(entries) = fs::read_dir(root) else {
        return BatteryReading::default();
    };

    let mut battery_candidates: Vec<(bool, String, PathBuf)> = Vec::new();
    let mut ac_online = false;

    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(kind) = read_trimmed(&path.join("type")) else {
            continue;
        };

        match kind.as_str() {
            "Battery" => {
                // Skip Bluetooth/HID peripheral batteries (`scope == "Device"`).
                if let Some(scope) = read_trimmed(&path.join("scope"))
                    && scope.eq_ignore_ascii_case("Device")
                {
                    continue;
                }
                let is_macsmc = name == "macsmc-battery";
                battery_candidates.push((is_macsmc, name, path));
            }
            "Mains" | "USB" | "USB_PD" | "USB_C" if read_i64(&path.join("online")) == Some(1) => {
                ac_online = true;
            }
            _ => {}
        }
    }

    // Prefer macsmc-battery, otherwise deterministic lexicographical order (e.g. BAT0).
    battery_candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let Some((_, name, bat_path)) = battery_candidates.into_iter().next() else {
        return BatteryReading::default();
    };

    let percent = read_i64(&bat_path.join("capacity"))
        .filter(|&v| (0..=100).contains(&v))
        .map(|v| v as u8);

    let status_text =
        read_trimmed(&bat_path.join("status")).unwrap_or_else(|| "Unknown".to_string());

    let on_battery = if status_text.eq_ignore_ascii_case("Discharging") {
        true
    } else if status_text.eq_ignore_ascii_case("Charging")
        || status_text.eq_ignore_ascii_case("Full")
    {
        false
    } else {
        !ac_online
    };

    // Power draw in Watts: `power_now` (uW) or `current_now` (uA) * `voltage_now` (uV).
    let power_watts = if let Some(pw) = read_i64(&bat_path.join("power_now")) {
        Some((pw.abs() as f64) / 1_000_000.0)
    } else if let (Some(curr), Some(volt)) = (
        read_i64(&bat_path.join("current_now")),
        read_i64(&bat_path.join("voltage_now")),
    ) {
        Some(((curr.abs() as f64) * (volt.abs() as f64)) / 1_000_000_000_000.0)
    } else {
        None
    };

    BatteryReading {
        present: true,
        supply_name: Some(name),
        percent,
        on_battery,
        status_text,
        power_watts,
    }
}

#[derive(Debug, Default)]
pub struct BatteryMonitor {
    last_sample: Option<BatterySample>,
    status: BatteryMonitorStatus,
}

impl BatteryMonitor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn status(&self) -> &BatteryMonitorStatus {
        &self.status
    }

    /// Evaluates the battery reading against current threshold and sleep-prevention state.
    /// Returns `Some(percent)` when the low-battery auto-stop threshold is crossed.
    pub fn evaluate(
        &mut self,
        reading: &BatteryReading,
        threshold: u8,
        effective_active: bool,
        now_ms: i64,
    ) -> Option<u8> {
        let mut trigger_auto_stop = None;

        let (state, current) = if threshold == 0 {
            (BatteryMonitorKind::Disabled, None)
        } else if !effective_active {
            (BatteryMonitorKind::Inactive, None)
        } else if !reading.present {
            (BatteryMonitorKind::Unavailable, None)
        } else if !reading.on_battery {
            (BatteryMonitorKind::AcPower, None)
        } else if let Some(percent) = reading.percent {
            let sample = BatterySample {
                percent,
                sampled_at_unix_ms: now_ms,
            };
            self.last_sample = Some(sample.clone());
            if percent <= threshold {
                trigger_auto_stop = Some(percent);
            }
            (BatteryMonitorKind::Sample, Some(sample))
        } else {
            (BatteryMonitorKind::Unavailable, None)
        };

        self.status = BatteryMonitorStatus {
            state,
            current,
            last_sample: self.last_sample.clone(),
            on_battery: reading.on_battery,
            hardware_percent: reading.percent,
            hardware_status: reading.status_text.clone(),
        };

        trigger_auto_stop
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triggers_auto_stop_only_when_active_on_battery_at_or_below_threshold() {
        let mut mon = BatteryMonitor::new();
        let discharging_15 = BatteryReading {
            present: true,
            supply_name: Some("macsmc-battery".to_string()),
            percent: Some(15),
            on_battery: true,
            status_text: "Discharging".to_string(),
            power_watts: Some(8.4),
        };

        // Threshold disabled -> never stops
        assert_eq!(mon.evaluate(&discharging_15, 0, true, 1000), None);
        assert_eq!(mon.status().state, BatteryMonitorKind::Disabled);

        // Inactive -> never stops
        assert_eq!(mon.evaluate(&discharging_15, 20, false, 2000), None);
        assert_eq!(mon.status().state, BatteryMonitorKind::Inactive);

        // Active, on AC -> never stops
        let on_ac = BatteryReading {
            on_battery: false,
            status_text: "Charging".to_string(),
            ..discharging_15.clone()
        };
        assert_eq!(mon.evaluate(&on_ac, 20, true, 3000), None);
        assert_eq!(mon.status().state, BatteryMonitorKind::AcPower);

        // Active, on battery, above threshold -> sample recorded, no stop
        let discharging_25 = BatteryReading {
            percent: Some(25),
            ..discharging_15.clone()
        };
        assert_eq!(mon.evaluate(&discharging_25, 20, true, 4000), None);
        assert_eq!(mon.status().state, BatteryMonitorKind::Sample);
        assert_eq!(mon.status().last_sample.as_ref().unwrap().percent, 25);

        // Active, on battery, <= threshold -> triggers auto-stop!
        assert_eq!(mon.evaluate(&discharging_15, 20, true, 5000), Some(15));
        assert_eq!(mon.status().last_sample.as_ref().unwrap().percent, 15);
    }

    #[test]
    fn desktop_without_battery_never_auto_stops() {
        let mut mon = BatteryMonitor::new();
        let none = BatteryReading::default();
        assert_eq!(mon.evaluate(&none, 20, true, 1000), None);
        assert_eq!(mon.status().state, BatteryMonitorKind::Unavailable);
    }
}
