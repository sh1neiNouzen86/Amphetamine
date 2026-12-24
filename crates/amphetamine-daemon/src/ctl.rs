use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use amphetamine_core::APP_VERSION;
use amphetamine_core::battery::read_system_battery;
use amphetamine_core::ipc::{
    DaemonSnapshot, IpcRequest, default_socket_path, ensure_daemon_and_send, find_daemon_binary,
    send_request,
};
use amphetamine_core::session::format_remaining_hms;
use amphetamine_core::settings::{SettingsPatch, SleepBlockMode, parse_quick_durations_csv};

fn print_help() {
    println!(
        "amphetamine-ctl {APP_VERSION} — CLI controller for Amphetamine on Linux/Omarchy\n\n\
         USAGE:\n  \
           amphetamine-ctl [--socket <path>] <command> [args...]\n\n\
         COMMANDS:\n  \
           status [--json]           Show current sleep prevention, session, and battery state\n  \
           stream                    Stream live JSONL daemon state updates (for bar plugins)\n  \
           toggle                    Toggle sleep prevention (cancels active session when turning off)\n  \
           on                        Enable standing sleep prevention\n  \
           off                       Disable standing sleep prevention\n  \
           start <dur|indefinite>    Start a timed (e.g. 15, 30m, 2h) or indefinite session\n  \
           extend [minutes]          Extend the active timed session (default: 15)\n  \
           cancel                    Cancel the active session\n  \
           set <key> <value>         Update setting (mode, battery-threshold, default-duration,\n  \
                                     quick-durations, launch-at-login, lid-sleep, shortcut)\n  \
           quit                      Stop amphetamined cleanly\n  \
           verify                    Run live hardware, session, and systemd-inhibit verification\n\n\
         ALIASES:\n  \
           --once     Same as `status --json`\n  \
           --stream   Same as `stream`\n  \
           --verify   Same as `verify`"
    );
}

fn parse_duration_arg(raw: &str) -> Result<Option<u32>, String> {
    let s = raw.trim().to_ascii_lowercase();
    if matches!(s.as_str(), "indefinite" | "indefinitely" | "inf" | "none") {
        return Ok(None);
    }
    if let Some(h) = s.strip_suffix('h') {
        let hours = h
            .parse::<u32>()
            .map_err(|_| format!("invalid hour duration '{raw}'"))?;
        return Ok(Some(hours.saturating_mul(60)));
    }
    let m_str = s.strip_suffix('m').unwrap_or(&s);
    let mins = m_str
        .parse::<u32>()
        .map_err(|_| format!("invalid duration '{raw}' (use minutes like 30, 2h, or indefinite)"))?;
    Ok(Some(mins))
}

fn parse_bool(raw: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "on" | "yes" => Ok(true),
        "false" | "0" | "off" | "no" => Ok(false),
        _ => Err(format!("invalid boolean '{raw}' (use true|false|on|off)")),
    }
}

fn print_human_snapshot(snap: &DaemonSnapshot) {
    let state_label = if snap.effective_active {
        "ACTIVE (Preventing sleep)"
    } else {
        "OFF (Normal sleep)"
    };
    println!("Amphetamine v{} — {}", snap.version, state_label);
    println!("  Standing toggle: {}", if snap.settings.prevent_sleep { "On" } else { "Off" });
    if snap.session.is_running {
        if let Some(rem) = snap.session.remaining_seconds {
            println!(
                "  Session:         Timed ({} remaining, {}m total)",
                format_remaining_hms(rem),
                snap.session.duration_minutes.unwrap_or(0)
            );
        } else {
            println!("  Session:         Indefinite");
        }
    } else {
        println!("  Session:         Idle");
    }
    println!(
        "  Block mode:      {} ({})",
        snap.settings.sleep_block_mode.label(),
        snap.settings.sleep_block_mode.as_str()
    );
    println!(
        "  Lid sleep block: {}",
        if snap.settings.prevent_lid_sleep { "Enabled" } else { "Disabled" }
    );
    println!(
        "  Inhibitor:       {} (pid={})",
        snap.inhibitor.backend,
        snap.inhibitor
            .logind_inhibit_pid
            .map(|p| p.to_string())
            .unwrap_or_else(|| "none".to_string())
    );
    if let Some(ref err) = snap.inhibitor.error {
        println!("  Inhibitor err:   {err}");
    }
    let bat_pct = snap
        .battery
        .hardware_percent
        .map(|p| format!("{p}%"))
        .unwrap_or_else(|| "N/A".to_string());
    println!(
        "  Battery:         {} ({}) — auto-stop threshold: {}",
        bat_pct,
        snap.battery.hardware_status,
        if snap.settings.battery_threshold == 0 {
            "Off".to_string()
        } else {
            format!("{}%", snap.settings.battery_threshold)
        }
    );
}

fn run_stream(socket_path: &Path) -> Result<(), String> {
    // Ensure daemon is running first.
    let _ = ensure_daemon_and_send(socket_path, &IpcRequest::Status)?;

    loop {
        match UnixStream::connect(socket_path) {
            Ok(mut stream) => {
                let mut req = serde_json::to_string(&IpcRequest::Subscribe)
                    .map_err(|e| format!("encode subscribe: {e}"))?;
                req.push('\n');
                if stream.write_all(req.as_bytes()).is_err() {
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
                let _ = stream.flush();
                let reader = BufReader::new(stream);
                let stdout = std::io::stdout();
                let mut out = stdout.lock();
                for line in reader.lines() {
                    match line {
                        Ok(l) if !l.trim().is_empty() => {
                            if writeln!(out, "{l}").is_err() || out.flush().is_err() {
                                return Ok(());
                            }
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
            }
            Err(_) => {
                let _ = ensure_daemon_and_send(socket_path, &IpcRequest::Status);
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn run_verify() -> Result<(), String> {
    println!("Running Amphetamine Linux/ARM64 live verification...\n");

    // 1. Hardware battery probe
    let bat = read_system_battery();
    if bat.present {
        println!(
            "[PASS] Power supply detected: {} ({}%, {}, on_battery={})",
            bat.supply_name.as_deref().unwrap_or("unknown"),
            bat.percent.unwrap_or(0),
            bat.status_text,
            bat.on_battery
        );
    } else {
        println!("[PASS] No system battery detected (desktop mode — auto-stop safely inactive)");
    }

    // 2. Spawn isolated daemon on a temporary socket & config
    let daemon_bin = find_daemon_binary()
        .ok_or_else(|| "amphetamined binary not found beside executable or on PATH".to_string())?;
    let tmp_dir = std::env::temp_dir().join(format!("amphetamine-verify-{}", std::process::id()));
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("create temp dir: {e}"))?;
    let sock = tmp_dir.join("verify.sock");
    let cfg = tmp_dir.join("settings.json");

    let mut child = Command::new(&daemon_bin)
        .args(["--socket"])
        .arg(&sock)
        .args(["--config"])
        .arg(&cfg)
        .env("AMPHETAMINE_NO_OMARCHY_IDLE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn daemon: {e}"))?;

    let result = (|| -> Result<(), String> {
        // Wait for daemon readiness
        let mut ready = false;
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(50));
            if send_request(&sock, &IpcRequest::Status).is_ok() {
                ready = true;
                break;
            }
        }
        if !ready {
            return Err("isolated amphetamined did not become ready".to_string());
        }
        println!("[PASS] Isolated amphetamined started on {}", sock.display());

        // Start a 30m timed session
        let start = send_request(
            &sock,
            &IpcRequest::StartSession {
                duration_minutes: Some(30),
            },
        )?;
        let snap = start
            .snapshot
            .ok_or_else(|| "missing snapshot from StartSession".to_string())?;
        if !snap.effective_active || !snap.session.is_running || snap.session.duration_minutes != Some(30) {
            return Err("StartSession(30) did not activate timed session".to_string());
        }
        println!(
            "[PASS] Timed session started (30m, inhibitor={}, pid={:?})",
            snap.inhibitor.backend, snap.inhibitor.logind_inhibit_pid
        );

        // Verify systemd-inhibit registration if available (retry briefly for async D-Bus registration)
        let mut found_inhibit = false;
        let mut systemd_available = false;
        for _ in 0..12 {
            if let Ok(out) = Command::new("systemd-inhibit").arg("--list").output()
                && out.status.success()
            {
                systemd_available = true;
                if String::from_utf8_lossy(&out.stdout).contains("Amphetamine") {
                    found_inhibit = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if systemd_available {
            if found_inhibit {
                println!("[PASS] systemd-logind confirms active 'Amphetamine' block inhibitor");
            } else {
                return Err("systemd-inhibit --list did not report active Amphetamine lock".to_string());
            }
        }

        // Extend session by 15m
        let ext = send_request(
            &sock,
            &IpcRequest::ExtendSession {
                additional_minutes: 15,
            },
        )?;
        let ext_snap = ext
            .snapshot
            .ok_or_else(|| "missing snapshot from ExtendSession".to_string())?;
        if ext_snap.session.duration_minutes != Some(45) {
            return Err("ExtendSession(15) did not update total duration to 45m".to_string());
        }
        println!("[PASS] Session extended to 45m");

        // Turning off via SetPreventSleep(false) must cancel the active timed session too
        let off = send_request(
            &sock,
            &IpcRequest::SetPreventSleep { enabled: false },
        )?;
        let c_snap = off
            .snapshot
            .ok_or_else(|| "missing snapshot from SetPreventSleep(false)".to_string())?;
        if c_snap.effective_active || c_snap.session.is_running || c_snap.inhibitor.active {
            return Err("SetPreventSleep(false) did not cancel session and release inhibitor".to_string());
        }
        println!("[PASS] Turning off cancelled active session and released inhibitor");

        let _ = send_request(&sock, &IpcRequest::Quit);
        Ok(())
    })();

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&tmp_dir);

    if result.is_ok() {
        println!("\nAll verification checks passed.");
    }
    result
}

fn build_set_patch(key: &str, value: &str) -> Result<SettingsPatch, String> {
    let mut patch = SettingsPatch::default();
    match key.trim().to_ascii_lowercase().as_str() {
        "mode" | "sleep-block-mode" => {
            let mode = SleepBlockMode::parse(value).ok_or_else(|| {
                "invalid mode (use prevent-display-sleep | prevent-app-suspension)".to_string()
            })?;
            patch.sleep_block_mode = Some(mode);
        }
        "battery-threshold" | "battery" => {
            let threshold = value
                .parse::<u8>()
                .map_err(|_| format!("invalid battery threshold '{value}' (0–100)"))?;
            patch.battery_threshold = Some(threshold);
        }
        "default-duration" | "duration" => {
            let dur = parse_duration_arg(value)?;
            patch.default_session_duration = Some(dur);
        }
        "quick-durations" => {
            let list = parse_quick_durations_csv(value)?;
            patch.quick_session_durations = Some(list);
        }
        "launch-at-login" | "autostart" => {
            patch.launch_at_login = Some(parse_bool(value)?);
        }
        "lid-sleep" | "prevent-lid-sleep" => {
            patch.prevent_lid_sleep = Some(parse_bool(value)?);
        }
        "shortcut" => {
            patch.shortcut = Some(value.to_string());
        }
        other => {
            return Err(format!("unknown setting key '{other}'"));
        }
    }
    Ok(patch)
}

fn main() {
    let mut socket_path = default_socket_path();
    let mut raw_args: Vec<String> = Vec::new();
    let mut args = std::env::args().skip(1);

    while let Some(arg) = args.next() {
        if arg == "--socket" {
            if let Some(p) = args.next() {
                socket_path = PathBuf::from(p);
            } else {
                eprintln!("error: --socket requires a path");
                std::process::exit(2);
            }
        } else {
            raw_args.push(arg);
        }
    }

    if raw_args.is_empty() {
        raw_args.push("status".to_string());
    }

    let cmd = raw_args[0].as_str();
    let rest = &raw_args[1..];

    let json_flag = rest.iter().any(|a| a == "--json");

    let run = || -> Result<(), String> {
        match cmd {
            "-h" | "--help" | "help" => {
                print_help();
                Ok(())
            }
            "-V" | "--version" => {
                println!("amphetamine-ctl {APP_VERSION}");
                Ok(())
            }
            "verify" | "--verify" => run_verify(),
            "stream" | "--stream" => run_stream(&socket_path),
            "--once" => {
                let resp = ensure_daemon_and_send(&socket_path, &IpcRequest::Status)?;
                let snap = resp.snapshot.ok_or_else(|| "missing snapshot".to_string())?;
                println!(
                    "{}",
                    serde_json::to_string(&snap).map_err(|e| e.to_string())?
                );
                Ok(())
            }
            "status" => {
                let resp = ensure_daemon_and_send(&socket_path, &IpcRequest::Status)?;
                let snap = resp.snapshot.ok_or_else(|| "missing snapshot".to_string())?;
                if json_flag {
                    println!(
                        "{}",
                        serde_json::to_string(&snap).map_err(|e| e.to_string())?
                    );
                } else {
                    print_human_snapshot(&snap);
                }
                Ok(())
            }
            "toggle" => {
                let resp = ensure_daemon_and_send(&socket_path, &IpcRequest::Toggle)?;
                finish_response(resp, json_flag)
            }
            "on" => {
                let resp = ensure_daemon_and_send(
                    &socket_path,
                    &IpcRequest::SetPreventSleep { enabled: true },
                )?;
                finish_response(resp, json_flag)
            }
            "off" => {
                let resp = ensure_daemon_and_send(
                    &socket_path,
                    &IpcRequest::SetPreventSleep { enabled: false },
                )?;
                finish_response(resp, json_flag)
            }
            "start" => {
                let dur_raw = rest
                    .first()
                    .ok_or_else(|| "usage: amphetamine-ctl start <minutes|2h|indefinite>".to_string())?;
                let duration_minutes = parse_duration_arg(dur_raw)?;
                let resp = ensure_daemon_and_send(
                    &socket_path,
                    &IpcRequest::StartSession { duration_minutes },
                )?;
                finish_response(resp, json_flag)
            }
            "extend" => {
                let mins = match rest.first().filter(|a| !a.starts_with("--")) {
                    Some(v) => v
                        .parse::<u32>()
                        .map_err(|_| format!("invalid extension minutes '{v}'"))?,
                    None => 15,
                };
                let resp = ensure_daemon_and_send(
                    &socket_path,
                    &IpcRequest::ExtendSession {
                        additional_minutes: mins,
                    },
                )?;
                finish_response(resp, json_flag)
            }
            "cancel" => {
                let resp = ensure_daemon_and_send(&socket_path, &IpcRequest::CancelSession)?;
                finish_response(resp, json_flag)
            }
            "set" => {
                if rest.len() < 2 {
                    return Err("usage: amphetamine-ctl set <key> <value>".to_string());
                }
                let patch = build_set_patch(&rest[0], &rest[1])?;
                let resp = ensure_daemon_and_send(
                    &socket_path,
                    &IpcRequest::UpdateSettings { patch },
                )?;
                finish_response(resp, json_flag)
            }
            "quit" | "stop" => {
                let resp = ensure_daemon_and_send(&socket_path, &IpcRequest::Quit)?;
                if !resp.ok {
                    return Err(resp.error.unwrap_or_else(|| "quit failed".to_string()));
                }
                println!("amphetamined stopped.");
                Ok(())
            }
            other => Err(format!("unknown command '{other}' (run with --help)")),
        }
    };

    if let Err(err) = run() {
        eprintln!("amphetamine-ctl: {err}");
        std::process::exit(1);
    }
}

fn finish_response(resp: amphetamine_core::ipc::IpcResponse, json_flag: bool) -> Result<(), String> {
    if !resp.ok {
        return Err(resp.error.unwrap_or_else(|| "request failed".to_string()));
    }
    if !resp.rejected_keys.is_empty() {
        return Err(format!(
            "rejected setting(s): {}",
            resp.rejected_keys.join(", ")
        ));
    }
    if let Some(snap) = resp.snapshot {
        if json_flag {
            println!(
                "{}",
                serde_json::to_string(&snap).map_err(|e| e.to_string())?
            );
        } else {
            print_human_snapshot(&snap);
        }
    }
    Ok(())
}
