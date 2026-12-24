use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use amphetamine_core::autostart::apply_launch_at_login;
use amphetamine_core::battery::{BatteryMonitor, read_system_battery};
use amphetamine_core::inhibit::SleepInhibitor;
use amphetamine_core::ipc::{
    DaemonSnapshot, IpcRequest, IpcResponse, MAX_IPC_LINE_BYTES, default_socket_path,
};
use amphetamine_core::notify::send_notification;
use amphetamine_core::session::{SessionEngine, is_effectively_active};
use amphetamine_core::settings::AppSettings;
use amphetamine_core::{APP_VERSION, now_unix_ms};

static SHUTDOWN: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_signal(_sig: libc::c_int) {
    SHUTDOWN.store(true, Ordering::SeqCst);
}

fn install_signal_handlers() {
    unsafe {
        libc::signal(libc::SIGINT, handle_signal as *const () as libc::sighandler_t);
        libc::signal(
            libc::SIGTERM,
            handle_signal as *const () as libc::sighandler_t,
        );
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

enum ClientMessage {
    Request {
        req: IpcRequest,
        stream: UnixStream,
    },
    Subscribe {
        stream: UnixStream,
    },
}

struct DaemonState {
    config_path: Option<PathBuf>,
    started_at: Instant,
    settings: AppSettings,
    session: SessionEngine,
    inhibitor: SleepInhibitor,
    battery_monitor: BatteryMonitor,
    last_battery_poll: Instant,
    last_tick_second: u64,
    subscribers: Vec<UnixStream>,
}

impl DaemonState {
    fn new(config_path: Option<PathBuf>) -> Self {
        let settings = match &config_path {
            Some(p) => AppSettings::load_from(p),
            None => AppSettings::load(),
        };
        let mut state = Self {
            config_path,
            started_at: Instant::now(),
            settings,
            session: SessionEngine::new(),
            inhibitor: SleepInhibitor::new(),
            battery_monitor: BatteryMonitor::new(),
            last_battery_poll: Instant::now() - Duration::from_secs(60),
            last_tick_second: 0,
            subscribers: Vec::new(),
        };
        state.sync_inhibitor();
        state.evaluate_battery(true);
        state
    }

    fn effective_active(&self) -> bool {
        is_effectively_active(self.settings.prevent_sleep, self.session.is_active())
    }

    fn save_settings(&self) -> Result<(), String> {
        match &self.config_path {
            Some(p) => self.settings.save_to(p),
            None => self.settings.save(),
        }
    }

    fn sync_inhibitor(&mut self) {
        let active = self.effective_active();
        self.inhibitor.sync(
            active,
            self.settings.sleep_block_mode,
            self.settings.prevent_lid_sleep,
        );
    }

    fn snapshot(&mut self) -> DaemonSnapshot {
        let now = now_unix_ms();
        DaemonSnapshot {
            version: APP_VERSION.to_string(),
            pid: std::process::id(),
            uptime_seconds: self.started_at.elapsed().as_secs(),
            effective_active: self.effective_active(),
            settings: self.settings.clone(),
            session: self.session.status(now),
            inhibitor: self.inhibitor.status(),
            battery: self.battery_monitor.status().clone(),
        }
    }

    fn broadcast(&mut self) {
        if self.subscribers.is_empty() {
            return;
        }
        let snap = self.snapshot();
        let Ok(mut line) = serde_json::to_string(&snap) else {
            return;
        };
        line.push('\n');
        let bytes = line.as_bytes();
        self.subscribers.retain_mut(|stream| {
            let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
            stream.write_all(bytes).is_ok()
        });
    }

    fn evaluate_battery(&mut self, force: bool) -> bool {
        if !force && self.last_battery_poll.elapsed() < Duration::from_secs(15) {
            return false;
        }
        self.last_battery_poll = Instant::now();
        let reading = read_system_battery();
        let prev_status = self.battery_monitor.status().clone();
        let effective = self.effective_active();
        let now = now_unix_ms();

        if let Some(percent) =
            self.battery_monitor
                .evaluate(&reading, self.settings.battery_threshold, effective, now)
        {
            let threshold = self.settings.battery_threshold;
            if self.settings.prevent_sleep {
                self.settings.prevent_sleep = false;
                let _ = self.save_settings();
            }
            self.session.cancel();
            self.sync_inhibitor();
            self.battery_monitor
                .evaluate(&reading, threshold, false, now);
            send_notification(
                "Amphetamine — Low battery",
                &format!(
                    "Battery at {percent}% (threshold {threshold}%). Sleep prevention was stopped."
                ),
            );
            return true;
        }

        self.battery_monitor.status() != &prev_status
    }

    fn tick(&mut self) {
        let now = now_unix_ms();
        let mut changed = false;

        if self.session.check_expiry(now) {
            self.sync_inhibitor();
            changed = true;
            if !self.effective_active() {
                send_notification(
                    "Amphetamine",
                    "Timed keep-awake session ended. Normal sleep resumed.",
                );
            }
        }

        if self.evaluate_battery(false) {
            changed = true;
        }

        let sec = self.started_at.elapsed().as_secs();
        let timed_tick = self.session.is_timed() && sec != self.last_tick_second;
        if timed_tick {
            self.last_tick_second = sec;
        }

        if changed || timed_tick {
            self.broadcast();
        }
    }

    fn handle_request(&mut self, req: IpcRequest) -> IpcResponse {
        match req {
            IpcRequest::Status | IpcRequest::Subscribe => IpcResponse::ok_snapshot(self.snapshot()),
            IpcRequest::Toggle => {
                if self.effective_active() {
                    self.settings.prevent_sleep = false;
                    self.session.cancel();
                    if let Err(err) = self.save_settings() {
                        return IpcResponse::err(err, Some(self.snapshot()));
                    }
                    self.inhibitor.force_restore_normal();
                } else {
                    self.settings.prevent_sleep = true;
                    if let Err(err) = self.save_settings() {
                        return IpcResponse::err(err, Some(self.snapshot()));
                    }
                    self.sync_inhibitor();
                }
                self.evaluate_battery(true);
                self.broadcast();
                IpcResponse::ok_snapshot(self.snapshot())
            }
            IpcRequest::SetPreventSleep { enabled } => {
                self.settings.prevent_sleep = enabled;
                if !enabled {
                    // Turning Prevent Sleep off must also cancel any active session and restore
                    // normal sleep/idle immediately.
                    self.session.cancel();
                }
                if let Err(err) = self.save_settings() {
                    return IpcResponse::err(err, Some(self.snapshot()));
                }
                if enabled {
                    self.sync_inhibitor();
                } else {
                    self.inhibitor.force_restore_normal();
                }
                self.evaluate_battery(true);
                self.broadcast();
                IpcResponse::ok_snapshot(self.snapshot())
            }
            IpcRequest::StartSession { duration_minutes } => {
                let now = now_unix_ms();
                match self.session.start(duration_minutes, now) {
                    Ok(_) => {
                        self.sync_inhibitor();
                        self.evaluate_battery(true);
                        self.broadcast();
                        IpcResponse::ok_snapshot(self.snapshot())
                    }
                    Err(err) => IpcResponse::err(err.message(), Some(self.snapshot())),
                }
            }
            IpcRequest::ExtendSession { additional_minutes } => {
                let now = now_unix_ms();
                match self.session.extend(additional_minutes, now) {
                    Ok(_) => {
                        self.broadcast();
                        IpcResponse::ok_snapshot(self.snapshot())
                    }
                    Err(err) => IpcResponse::err(err.message(), Some(self.snapshot())),
                }
            }
            IpcRequest::CancelSession => {
                self.session.cancel();
                if self.effective_active() {
                    self.sync_inhibitor();
                } else {
                    self.inhibitor.force_restore_normal();
                }
                self.evaluate_battery(true);
                self.broadcast();
                IpcResponse::ok_snapshot(self.snapshot())
            }
            IpcRequest::UpdateSettings { patch } => {
                let prev_launch = self.settings.launch_at_login;
                let merged = self.settings.apply_patch(&patch);
                self.settings = merged.settings;
                if patch.prevent_sleep == Some(false) {
                    self.session.cancel();
                }

                if self.settings.launch_at_login != prev_launch
                    && let Err(err) = apply_launch_at_login(self.settings.launch_at_login)
                {
                    self.settings.launch_at_login = prev_launch;
                    return IpcResponse::err(err, Some(self.snapshot()));
                }

                if let Err(err) = self.save_settings() {
                    return IpcResponse::err(err, Some(self.snapshot()));
                }
                if self.effective_active() {
                    self.sync_inhibitor();
                } else if patch.prevent_sleep == Some(false) {
                    self.inhibitor.force_restore_normal();
                } else {
                    self.sync_inhibitor();
                }
                self.evaluate_battery(true);
                self.broadcast();
                IpcResponse::ok_with_rejected(self.snapshot(), merged.rejected_keys)
            }
            IpcRequest::Quit => {
                SHUTDOWN.store(true, Ordering::SeqCst);
                self.inhibitor.release();
                IpcResponse::ok_snapshot(self.snapshot())
            }
        }
    }
}

fn read_client_message(mut stream: UnixStream, tx: mpsc::Sender<ClientMessage>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let mut line = String::new();
    let read_res = {
        let limited = (&stream).take(MAX_IPC_LINE_BYTES as u64);
        let mut reader = BufReader::new(limited);
        reader.read_line(&mut line)
    };

    let Ok(bytes_read) = read_res else {
        return;
    };
    if bytes_read == 0 || line.trim().is_empty() {
        return;
    }

    match serde_json::from_str::<IpcRequest>(line.trim()) {
        Ok(IpcRequest::Subscribe) => {
            let _ = tx.send(ClientMessage::Subscribe { stream });
        }
        Ok(req) => {
            let _ = tx.send(ClientMessage::Request { req, stream });
        }
        Err(err) => {
            let resp = IpcResponse::err(format!("invalid request: {err}"), None);
            if let Ok(mut out) = serde_json::to_string(&resp) {
                out.push('\n');
                let _ = stream.write_all(out.as_bytes());
            }
        }
    }
}

fn bind_socket(socket_path: &Path) -> Result<UnixListener, String> {
    if let Some(parent) = socket_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create socket dir: {e}"))?;
    }

    if socket_path.exists() {
        if UnixStream::connect(socket_path).is_ok() {
            return Err(format!(
                "amphetamined is already running on {}",
                socket_path.display()
            ));
        }
        fs::remove_file(socket_path).map_err(|e| format!("remove stale socket: {e}"))?;
    }

    let listener = UnixListener::bind(socket_path)
        .map_err(|e| format!("bind {}: {e}", socket_path.display()))?;
    fs::set_permissions(socket_path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("chmod socket 0600: {e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("set nonblocking: {e}"))?;
    Ok(listener)
}

fn print_help() {
    println!(
        "amphetamined {APP_VERSION} — Linux/Omarchy sleep-inhibition daemon\n\n\
         USAGE:\n  \
           amphetamined [--socket <path>] [--config <path>]\n\n\
         OPTIONS:\n  \
           --socket <path>   Override Unix control socket path\n  \
           --config <path>   Override settings.json path\n  \
           --version         Print version and exit\n  \
           -h, --help        Show this help message"
    );
}

fn main() {
    let mut socket_path = default_socket_path();
    let mut config_path: Option<PathBuf> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => {
                if let Some(v) = args.next() {
                    socket_path = PathBuf::from(v);
                } else {
                    eprintln!("error: --socket requires a path");
                    std::process::exit(2);
                }
            }
            "--config" => {
                if let Some(v) = args.next() {
                    config_path = Some(PathBuf::from(v));
                } else {
                    eprintln!("error: --config requires a path");
                    std::process::exit(2);
                }
            }
            "--version" | "-V" => {
                println!("amphetamined {APP_VERSION}");
                return;
            }
            "--help" | "-h" => {
                print_help();
                return;
            }
            other => {
                eprintln!("error: unknown argument '{other}'");
                std::process::exit(2);
            }
        }
    }

    install_signal_handlers();

    let listener = match bind_socket(&socket_path) {
        Ok(l) => l,
        Err(err) => {
            eprintln!("amphetamined: {err}");
            std::process::exit(1);
        }
    };

    // Keep DaemonState on the long-lived main thread so child processes spawned with
    // PR_SET_PDEATHSIG(SIGTERM) stay bound to the daemon lifetime, not transient worker threads.
    let mut state = DaemonState::new(config_path);
    let (tx, rx) = mpsc::channel::<ClientMessage>();

    let mut last_tick = Instant::now();
    while !SHUTDOWN.load(Ordering::SeqCst) {
        let mut did_work = false;

        while let Ok((stream, _)) = listener.accept() {
            did_work = true;
            let sender = tx.clone();
            thread::spawn(move || read_client_message(stream, sender));
        }

        while let Ok(msg) = rx.try_recv() {
            did_work = true;
            match msg {
                ClientMessage::Subscribe { mut stream } => {
                    let snap = state.snapshot();
                    if let Ok(mut out) = serde_json::to_string(&snap) {
                        out.push('\n');
                        if stream.write_all(out.as_bytes()).is_ok() {
                            let _ = stream.flush();
                            state.subscribers.push(stream);
                        }
                    }
                }
                ClientMessage::Request { req, mut stream } => {
                    let resp = state.handle_request(req);
                    if let Ok(mut out) = serde_json::to_string(&resp) {
                        out.push('\n');
                        let _ = stream.write_all(out.as_bytes());
                        let _ = stream.flush();
                    }
                }
            }
        }

        if last_tick.elapsed() >= Duration::from_millis(250) {
            last_tick = Instant::now();
            state.tick();
        }

        if !did_work {
            thread::sleep(Duration::from_millis(20));
        }
    }

    state.inhibitor.release();
    state.subscribers.clear();
    let _ = fs::remove_file(&socket_path);
}
