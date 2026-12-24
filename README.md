# Amphetamine for ARM64 Linux (Omarchy)

> **Attribution — Please star the original project!**
> This project is a native Linux / ARM64 Rust rewrite inspired by **[iworkforces/Amphetamine](https://github.com/iworkforces/Amphetamine)**, the keep-awake tray utility for macOS and Windows.
> If you find this useful, **please head over and star the original repository: [https://github.com/iworkforces/Amphetamine](https://github.com/iworkforces/Amphetamine)**!

![Amphetamine for Omarchy](preview.png)

A native keep-awake utility built for **ARM64 Linux** and **Omarchy** (Arch Linux ARM / Apple Silicon and generic Linux systems).

> **One principle:** Do one thing and do it best.

- **Native Rust + GPUI + Quickshell** — zero Electron/Node/TypeScript code on `dev` (the original upstream history remains untouched on `main`). Built as a shared Rust core (`amphetamine-core`), a lightweight background inhibitor daemon (`amphetamined`) and CLI controller (`amphetamine-ctl`), a GPU-accelerated **GPUI** Wayland/X11 settings and session companion (`omarchy-amphetamine`), and an **Omarchy Shell** bar plugin (`Quickshell` QML).
- **Real Linux sleep inhibition** — uses `systemd-inhibit` block locks (`idle:sleep`, `sleep`, and optional `handle-lid-switch`) with `PR_SET_PDEATHSIG(SIGTERM)` leak protection, integrated with Omarchy's idle service (`~/.local/state/omarchy/indicators/stay-awake`) without clobbering manual `omarchy-toggle-idle` state.
- **Direct Linux battery telemetry** — reads `/sys/class/power_supply/` directly (preferring Apple Silicon `macsmc-battery`, skipping peripheral HID batteries) with zero subprocess overhead.

## Architecture

| Component | Path | Stack | Role |
|---|---|---|---|
| **Core Engine** | `crates/amphetamine-core` | Rust | Domain settings & validation, wall-clock session engine, Linux `power_supply` battery monitor, `systemd-inhibit` + Omarchy idle backend, Unix socket IPC protocol, and Omarchy `colors.toml` theme loader |
| **Daemon & CLI** | `crates/amphetamine-daemon` | Rust (`std`-only) | Background sleep-inhibition service (`amphetamined`) with `0600` Unix socket + streaming JSONL subscriptions, and CLI controller (`amphetamine-ctl`) |
| **Desktop App** | `crates/amphetamine-app` (`omarchy-amphetamine`) | Rust + **GPUI** | GPU-accelerated native Wayland/X11 companion for Session control, Settings, and About with live Omarchy theming and keyboard-first navigation |
| **Omarchy Bar Plugin** | `manifest.json`, `Panel.qml`, `components/` | Quickshell QML | Live coffee-cup bar indicator with optional countdown pill, right-click instant toggle, and quick-session `PopupCard` |

## Features

1. **Two Sleep Block Modes** — `prevent-display-sleep` (keeps display on, blocks screensaver/lock and system suspend) or `prevent-app-suspension` (allows display sleep/lock while keeping the system awake).
2. **Optional Lid-Close Sleep Inhibition** — Optionally includes `handle-lid-switch` in the `systemd-inhibit` block lock so laptops can stay awake with the lid closed.
3. **Wall-Clock Session Timer** — Timed (up to 24 hours) or indefinite sessions with quick preset chips (`15m`, `30m`, `1h`, `2h`, `Indefinitely`), `+15m` extension, and cancellation. Uses wall-clock timestamps so countdowns stay accurate across system suspend/resume.
4. **Battery-Aware Auto-Disable** — Monitors live battery charge via `/sys/class/power_supply/` and automatically stops sleep prevention (plus sends a desktop notification) when discharging at or below the configured threshold (`0` = disabled). Desktops without a battery never auto-stop.
5. **Launch at Login** — Managed cleanly via `systemctl --user enable/disable omarchy-amphetamine.service` with XDG autostart fallback.
6. **Zero-Polling Bar Widget** — `Panel.qml` subscribes to `amphetamine-ctl stream` over a local Unix socket; updates arrive instantaneously on state changes and tick once per second only while a timed session is active.
7. **Hyprland Global Shortcut Ready** — Bind `amphetamine-ctl toggle` to your preferred keybinding (e.g. `Super+Shift+A`) in `~/.config/hypr/bindings.conf`.

## External Dependencies

- **Runtime:** `systemd` (`systemd-inhibit`), Omarchy Shell (`omarchy-shell` / Quickshell for the bar plugin). Optional: `omarchy-notification-send` or `libnotify` (`notify-send`) for desktop notifications.
- **Build-time (from source via `./setup` or `makepkg`):** Rust toolchain (`cargo` / `rustc`), `pkgconf`, `wayland`, `libxkbcommon`, `libxcb`, `fontconfig`, `freetype2`, and `vulkan-headers` / `vulkan-icd-loader`.

## Installation

### Option 1: Omarchy Plugin + Local Build (Recommended)

```bash
omarchy plugin add https://github.com/sh1neiNouzen86/Amphetamine --enable \
  && ~/.config/omarchy/plugins/io.github.sh1neinouzen86.amphetamine/setup
```

*(Optional)* Place or move Amphetamine on the Omarchy bar:

```bash
omarchy bar put io.github.sh1neinouzen86.amphetamine --section right
```

*(Optional)* Enable the background user service at login:

```bash
systemctl --user enable --now omarchy-amphetamine.service
```

### Option 2: Prebuilt Release Tarball (GitHub Releases)

Download the `aarch64-unknown-linux-gnu` release archive from [GitHub Releases](https://github.com/sh1neiNouzen86/Amphetamine/releases), verify `SHA256SUMS`, and install into `~/.local`:

```bash
tar -xzf omarchy-amphetamine-*-aarch64-unknown-linux-gnu.tar.gz
install -Dm755 amphetamined ~/.local/bin/amphetamined
install -Dm755 amphetamine-ctl ~/.local/bin/amphetamine-ctl
install -Dm755 omarchy-amphetamine ~/.local/bin/omarchy-amphetamine
install -Dm644 share/omarchy-amphetamine.desktop ~/.local/share/applications/omarchy-amphetamine.desktop
install -Dm644 share/omarchy-amphetamine.svg ~/.local/share/icons/hicolor/scalable/apps/omarchy-amphetamine.svg
install -Dm644 share/omarchy-amphetamine.service ~/.config/systemd/user/omarchy-amphetamine.service
sed -i "s|@BINDIR@|$HOME/.local/bin|g" ~/.config/systemd/user/omarchy-amphetamine.service
systemctl --user daemon-reload
```

### Option 3: Arch / Omarchy Package (`PKGBUILD`)

Build directly from your verified local repository checkout:

```bash
cd packaging
makepkg -si
```

## CLI Usage (`amphetamine-ctl`)

```bash
# Show current status (or JSON snapshot)
amphetamine-ctl status
amphetamine-ctl status --json

# Toggle sleep prevention (great for Hyprland bindings.conf)
amphetamine-ctl toggle

# Standing sleep prevention on / off
amphetamine-ctl on
amphetamine-ctl off

# Start timed or indefinite sessions
amphetamine-ctl start 30
amphetamine-ctl start 2h
amphetamine-ctl start indefinite

# Extend or cancel active session
amphetamine-ctl extend 15
amphetamine-ctl cancel

# Update persisted settings
amphetamine-ctl set mode prevent-app-suspension
amphetamine-ctl set battery-threshold 20
amphetamine-ctl set lid-sleep true
amphetamine-ctl set quick-durations "15,30,60,120"

# Run live hardware, session, and systemd-inhibit verification
amphetamine-ctl verify
```

### Hyprland Global Shortcut

Add to `~/.config/hypr/bindings.conf`:

```ini
bindd = SUPER SHIFT, A, Toggle Amphetamine, exec, amphetamine-ctl toggle
```

## GPUI App Shortcuts (`omarchy-amphetamine`)

| Key | Action |
|---|---|
| `Space` | Toggle sleep prevention |
| `1` / `2` / `3` | Jump to Session (`1`), Settings (`2`), or About (`3`) |
| `Tab` / `Shift+Tab` | Next / previous tab |
| `E` | Extend active timed session by `+15m` |
| `C` | Cancel active session |
| `M` | Switch sleep block mode |
| `R` | Refresh daemon status & reload Omarchy theme |
| `Q` / `Esc` | Quit |

## Bar Plugin Settings

Configure via `omarchy bar set io.github.sh1neinouzen86.amphetamine <key> <value> --json` or `~/.config/omarchy/shell.json`:

- `showCountdown` (`true`) — display compact remaining time next to the bar icon during timed sessions
- `ctlPath` (`""`) — override path to `amphetamine-ctl` (auto-discovers on `PATH` and `~/.local/bin`)

**Bar click actions:** Left-click opens the popover, right-click toggles sleep prevention immediately, middle-click opens `omarchy-amphetamine`.

## Removal / Uninstall

```bash
omarchy bar remove io.github.sh1neinouzen86.amphetamine || true
omarchy plugin remove io.github.sh1neinouzen86.amphetamine
systemctl --user disable --now omarchy-amphetamine.service 2>/dev/null || true
rm -f ~/.local/bin/amphetamined \
      ~/.local/bin/amphetamine-ctl \
      ~/.local/bin/omarchy-amphetamine \
      ~/.local/share/applications/omarchy-amphetamine.desktop \
      ~/.local/share/icons/hicolor/scalable/apps/omarchy-amphetamine.svg \
      ~/.config/systemd/user/omarchy-amphetamine.service
systemctl --user daemon-reload 2>/dev/null || true
```

If installed via `makepkg -si`, remove with `sudo pacman -Rns omarchy-amphetamine`.

## Permissions & Security

- **Strictly local & offline:** Zero network calls, zero telemetry, zero updater binaries.
- **Unprivileged operation:** `amphetamined`, `amphetamine-ctl`, and `omarchy-amphetamine` run entirely as your desktop user. No `sudo`, Polkit, or root helpers are required.
- **Owner-only IPC:** Control socket at `$XDG_RUNTIME_DIR/omarchy-amphetamine.sock` is created with mode `0600` and enforces bounded request sizes (`16 KiB`).
- **Leak-proof inhibitors:** Spawned `systemd-inhibit` locks set `PR_SET_PDEATHSIG(SIGTERM)` so an unexpected daemon exit releases locks immediately.

## Credits & License

- **Original project:** [iworkforces/Amphetamine](https://github.com/iworkforces/Amphetamine) — if you like this Linux/Omarchy port, **please star [iworkforces/Amphetamine](https://github.com/iworkforces/Amphetamine)!**
- **License:** MIT — see [LICENSE](LICENSE).
