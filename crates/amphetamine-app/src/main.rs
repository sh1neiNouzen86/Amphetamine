use std::path::PathBuf;
use std::time::Duration;

use amphetamine_core::APP_VERSION;
use amphetamine_core::battery::BatteryMonitorKind;
use amphetamine_core::ipc::{
    DaemonSnapshot, IpcRequest, default_socket_path, ensure_daemon_and_send,
};
use amphetamine_core::session::{format_duration_chip, format_remaining_hms};
use amphetamine_core::settings::{SettingsPatch, SleepBlockMode};
use amphetamine_core::theme::{OmarchyTheme, RgbColor};
use gpui::{
    App, Bounds, Context, FocusHandle, FontWeight, Hsla, KeyBinding, SharedString, Window,
    WindowBounds, WindowOptions, actions, div, prelude::*, px, rgb, rgba, size,
};
use gpui_platform::application;

const MONO_FONT: &str = "JetBrainsMono Nerd Font";

actions!(
    amphetamine_app,
    [
        QuitApp,
        NextTab,
        PrevTab,
        TabSession,
        TabSettings,
        TabAbout,
        ToggleActive,
        CancelActiveSession,
        ExtendActiveSession,
        ToggleBlockMode,
        RefreshNow,
    ]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppTab {
    Session,
    Settings,
    About,
}

impl AppTab {
    fn next(self) -> Self {
        match self {
            Self::Session => Self::Settings,
            Self::Settings => Self::About,
            Self::About => Self::Session,
        }
    }

    fn prev(self) -> Self {
        match self {
            Self::Session => Self::About,
            Self::Settings => Self::Session,
            Self::About => Self::Settings,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Session => "Session",
            Self::Settings => "Settings",
            Self::About => "About",
        }
    }
}

fn gpui_rgb(c: RgbColor) -> Hsla {
    rgb(c.to_u32()).into()
}

fn gpui_rgba(c: RgbColor, alpha: u8) -> Hsla {
    rgba((c.to_u32() << 8) | (alpha as u32)).into()
}

struct AmphetamineApp {
    focus_handle: FocusHandle,
    socket_path: PathBuf,
    snapshot: Option<DaemonSnapshot>,
    error_message: Option<String>,
    status_toast: Option<String>,
    theme: OmarchyTheme,
    theme_override: Option<String>,
    active_tab: AppTab,
    tick_count: u64,
}

impl AmphetamineApp {
    fn new(
        initial_tab: AppTab,
        socket_path: PathBuf,
        theme_override: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme = theme_override
            .as_deref()
            .and_then(OmarchyTheme::load_named)
            .unwrap_or_else(OmarchyTheme::load_live);

        let (snapshot, error_message) =
            match ensure_daemon_and_send(&socket_path, &IpcRequest::Status) {
                Ok(resp) if resp.ok => (resp.snapshot, None),
                Ok(resp) => (resp.snapshot, resp.error),
                Err(err) => (None, Some(err)),
            };

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let sock_bg = socket_path.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let fast = this
                    .read_with(cx, |app, _| {
                        app.snapshot
                            .as_ref()
                            .is_some_and(|s| s.session.is_running && s.session.remaining_seconds.is_some())
                    })
                    .unwrap_or(false);

                let delay = if fast {
                    Duration::from_millis(500)
                } else {
                    Duration::from_millis(1200)
                };
                cx.background_executor().timer(delay).await;

                let s = sock_bg.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move { ensure_daemon_and_send(&s, &IpcRequest::Status) })
                    .await;

                let updated = this.update(cx, |app, cx| {
                    app.tick_count += 1;
                    match res {
                        Ok(resp) if resp.ok => {
                            app.snapshot = resp.snapshot;
                            app.error_message = None;
                        }
                        Ok(resp) => {
                            if let Some(snap) = resp.snapshot {
                                app.snapshot = Some(snap);
                            }
                            app.error_message = resp.error;
                        }
                        Err(err) => {
                            app.error_message = Some(err);
                        }
                    }
                    if app.tick_count.is_multiple_of(4) && app.theme_override.is_none() {
                        app.theme = OmarchyTheme::load_live();
                    }
                    cx.notify();
                });

                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            focus_handle,
            socket_path,
            snapshot,
            error_message,
            status_toast: None,
            theme,
            theme_override,
            active_tab: initial_tab,
            tick_count: 0,
        }
    }

    fn send_cmd(&mut self, req: IpcRequest, toast: Option<&str>, cx: &mut Context<Self>) {
        match ensure_daemon_and_send(&self.socket_path, &req) {
            Ok(resp) => {
                if let Some(snap) = resp.snapshot {
                    self.snapshot = Some(snap);
                }
                if !resp.ok {
                    self.error_message = resp.error;
                    self.status_toast = None;
                } else if !resp.rejected_keys.is_empty() {
                    self.error_message = Some(format!(
                        "Rejected setting(s): {}",
                        resp.rejected_keys.join(", ")
                    ));
                    self.status_toast = None;
                } else {
                    self.error_message = None;
                    self.status_toast = toast.map(ToString::to_string);
                }
            }
            Err(err) => {
                self.error_message = Some(err);
                self.status_toast = None;
            }
        }
        cx.notify();
    }

    fn update_patch(&mut self, patch: SettingsPatch, toast: &str, cx: &mut Context<Self>) {
        self.send_cmd(IpcRequest::UpdateSettings { patch }, Some(toast), cx);
    }

    fn reload_theme(&mut self) {
        self.theme = self
            .theme_override
            .as_deref()
            .and_then(OmarchyTheme::load_named)
            .unwrap_or_else(OmarchyTheme::load_live);
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let effective = self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.effective_active);
        let status_color = if effective { t.green } else { t.muted };
        let status_label = if effective { "AWAKE" } else { "SLEEP NORMAL" };

        let tab_btn = |tab: AppTab, cx: &mut Context<Self>| {
            let active = self.active_tab == tab;
            let bg = if active {
                gpui_rgb(t.accent)
            } else {
                gpui_rgba(t.surface_elevated, 0)
            };
            let fg = if active {
                gpui_rgb(t.accent_foreground)
            } else {
                gpui_rgb(t.muted)
            };
            div()
                .id(SharedString::from(format!("tab-{}", tab.label())))
                .px(px(12.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(bg)
                .text_color(fg)
                .text_size(px(12.0))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .cursor_pointer()
                .hover(|s| {
                    if active {
                        s
                    } else {
                        s.bg(gpui_rgb(t.surface_elevated))
                            .text_color(gpui_rgb(t.foreground))
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.active_tab = tab;
                    cx.notify();
                }))
                .child(tab.label())
        };

        div()
            .w_full()
            .px(px(18.0))
            .py(px(12.0))
            .bg(gpui_rgb(t.surface))
            .border_b_1()
            .border_color(gpui_rgb(t.border))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .size(px(10.0))
                            .rounded(px(99.0))
                            .bg(gpui_rgb(status_color)),
                    )
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(gpui_rgb(t.foreground))
                            .child("Amphetamine"),
                    )
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(gpui_rgba(status_color, 36))
                            .border_1()
                            .border_color(gpui_rgba(status_color, 110))
                            .text_size(px(10.0))
                            .font_family(MONO_FONT)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(gpui_rgb(status_color))
                            .child(status_label),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .p(px(3.0))
                    .rounded(px(8.0))
                    .bg(gpui_rgb(t.background))
                    .border_1()
                    .border_color(gpui_rgb(t.border))
                    .child(tab_btn(AppTab::Session, cx))
                    .child(tab_btn(AppTab::Settings, cx))
                    .child(tab_btn(AppTab::About, cx)),
            )
    }

    fn render_session_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let snap = self.snapshot.as_ref();
        let effective = snap.is_some_and(|s| s.effective_active);
        let session = snap.map(|s| &s.session);
        let settings = snap.map(|s| &s.settings);

        let hero_value = match session {
            Some(s) if s.is_running => match s.remaining_seconds {
                Some(rem) => format_remaining_hms(rem),
                None => "INDEFINITE".to_string(),
            },
            _ if effective => "INDEFINITE".to_string(),
            _ => "OFF".to_string(),
        };

        let hero_subtitle = if effective {
            match settings.map(|s| s.sleep_block_mode).unwrap_or_default() {
                SleepBlockMode::PreventDisplaySleep => {
                    "Display and system sleep are currently blocked."
                }
                SleepBlockMode::PreventAppSuspension => {
                    "System suspend is blocked; display may still sleep."
                }
            }
        } else {
            "System idle, screensaver, and suspend behave normally."
        };

        let quick_durations: Vec<u32> = settings
            .map(|s| s.quick_session_durations.clone())
            .unwrap_or_else(|| vec![15, 30, 60, 120]);
        let session_running = session.is_some_and(|s| s.is_running);
        let can_extend = session.is_some_and(|s| {
            s.is_running
                && s.duration_minutes.is_some()
                && s.remaining_seconds.is_some_and(|r| r > 0)
        });

        let inhibitor_text = snap
            .map(|s| {
                if s.inhibitor.active {
                    s.inhibitor.backend.clone()
                } else {
                    "Inactive".to_string()
                }
            })
            .unwrap_or_else(|| "Disconnected".to_string());

        let inhibitor_sub = snap
            .and_then(|s| s.inhibitor.logind_inhibit_pid)
            .map(|pid| format!("logind pid {pid}"))
            .unwrap_or_else(|| "No active lock".to_string());

        let mode_text = settings
            .map(|s| s.sleep_block_mode.label())
            .unwrap_or("Keep display awake");
        let mode_sub = if settings.is_some_and(|s| s.prevent_lid_sleep) {
            "Lid-close sleep blocked"
        } else {
            "Normal lid behavior"
        };

        let (bat_text, bat_sub) = match snap {
            Some(s) => {
                let pct = s
                    .battery
                    .hardware_percent
                    .map(|p| format!("{p}%"))
                    .unwrap_or_else(|| "Desktop".to_string());
                let thresh = if s.settings.battery_threshold == 0 {
                    "Auto-stop off".to_string()
                } else {
                    format!("Auto-stop ≤ {}%", s.settings.battery_threshold)
                };
                (format!("{pct} · {}", s.battery.hardware_status), thresh)
            }
            None => ("Unavailable".to_string(), "Daemon offline".to_string()),
        };

        let accent_bg = if effective {
            gpui_rgb(t.green)
        } else {
            gpui_rgb(t.accent)
        };
        let accent_fg = if effective {
            gpui_rgb(if t.green.relative_luminance() > 0.179 {
                RgbColor::new(0x00, 0x00, 0x00)
            } else {
                RgbColor::new(0xff, 0xff, 0xff)
            })
        } else {
            gpui_rgb(t.accent_foreground)
        };

        let mut quick_row = div().flex().flex_wrap().gap(px(8.0));
        for mins in quick_durations {
            let label = format_duration_chip(mins);
            let is_active_dur =
                session_running && session.and_then(|s| s.duration_minutes) == Some(mins);
            quick_row = quick_row.child(
                div()
                    .id(SharedString::from(format!("chip-{mins}")))
                    .px(px(14.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(if is_active_dur {
                        gpui_rgba(t.accent, 42)
                    } else {
                        gpui_rgb(t.surface_elevated)
                    })
                    .border_1()
                    .border_color(if is_active_dur {
                        gpui_rgb(t.accent)
                    } else {
                        gpui_rgb(t.border)
                    })
                    .text_size(px(13.0))
                    .font_family(MONO_FONT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if is_active_dur {
                        gpui_rgb(t.accent)
                    } else {
                        gpui_rgb(t.foreground)
                    })
                    .cursor_pointer()
                    .hover(|s| s.border_color(gpui_rgb(t.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send_cmd(
                            IpcRequest::StartSession {
                                duration_minutes: Some(mins),
                            },
                            Some(&format!("Started {} session", format_duration_chip(mins))),
                            cx,
                        );
                    }))
                    .child(label),
            );
        }

        let is_indef =
            session_running && session.and_then(|s| s.duration_minutes).is_none();
        quick_row = quick_row.child(
            div()
                .id("chip-indefinite")
                .px(px(14.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(if is_indef {
                    gpui_rgba(t.accent, 42)
                } else {
                    gpui_rgb(t.surface_elevated)
                })
                .border_1()
                .border_color(if is_indef {
                    gpui_rgb(t.accent)
                } else {
                    gpui_rgb(t.border)
                })
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if is_indef {
                    gpui_rgb(t.accent)
                } else {
                    gpui_rgb(t.foreground)
                })
                .cursor_pointer()
                .hover(|s| s.border_color(gpui_rgb(t.accent)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.send_cmd(
                        IpcRequest::StartSession {
                            duration_minutes: None,
                        },
                        Some("Started indefinite session"),
                        cx,
                    );
                }))
                .child("Indefinitely"),
        );

        let kpi_card = |title: &str, value: String, subtitle: String| {
            div()
                .flex_1()
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(gpui_rgb(t.surface))
                .border_1()
                .border_color(gpui_rgb(t.border))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(gpui_rgb(t.muted))
                        .child(title.to_uppercase()),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(gpui_rgb(t.foreground))
                        .child(value),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(gpui_rgb(t.muted))
                        .child(subtitle),
                )
        };

        let mut action_bar = div().flex().items_center().gap(px(8.0)).child(
            div()
                .id("primary-toggle-btn")
                .px(px(16.0))
                .py(px(9.0))
                .rounded(px(8.0))
                .bg(accent_bg)
                .text_color(accent_fg)
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.send_cmd(IpcRequest::Toggle, None, cx);
                }))
                .child(if effective {
                    "Disable Keep-Awake"
                } else {
                    "Prevent Sleep"
                }),
        );

        if can_extend {
            action_bar = action_bar.child(
                div()
                    .id("extend-session-btn")
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(8.0))
                    .bg(gpui_rgb(t.surface_elevated))
                    .border_1()
                    .border_color(gpui_rgb(t.border))
                    .text_color(gpui_rgb(t.foreground))
                    .text_size(px(13.0))
                    .font_family(MONO_FONT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .hover(|s| s.border_color(gpui_rgb(t.accent)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.send_cmd(
                            IpcRequest::ExtendSession {
                                additional_minutes: 15,
                            },
                            Some("Extended session by +15m"),
                            cx,
                        );
                    }))
                    .child("+15m"),
            );
        }

        if session_running {
            action_bar = action_bar.child(
                div()
                    .id("cancel-session-btn")
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(8.0))
                    .bg(gpui_rgba(t.red, 30))
                    .border_1()
                    .border_color(gpui_rgba(t.red, 110))
                    .text_color(gpui_rgb(t.red))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.send_cmd(
                            IpcRequest::CancelSession,
                            Some("Session cancelled"),
                            cx,
                        );
                    }))
                    .child("Cancel Session"),
            );
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .w_full()
                    .p(px(18.0))
                    .rounded(px(12.0))
                    .bg(gpui_rgb(t.surface))
                    .border_1()
                    .border_color(if effective {
                        gpui_rgba(t.green, 120)
                    } else {
                        gpui_rgb(t.border)
                    })
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(gpui_rgb(t.muted))
                                    .child("SLEEP PREVENTION"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_family(MONO_FONT)
                                    .text_color(gpui_rgb(t.muted))
                                    .child("Space to toggle"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(34.0))
                            .font_family(MONO_FONT)
                            .font_weight(FontWeight::BOLD)
                            .text_color(if effective {
                                gpui_rgb(t.green)
                            } else {
                                gpui_rgb(t.foreground)
                            })
                            .child(hero_value),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(gpui_rgb(t.muted))
                            .child(hero_subtitle),
                    )
                    .child(action_bar),
            )
            .child(
                div()
                    .w_full()
                    .p(px(16.0))
                    .rounded(px(12.0))
                    .bg(gpui_rgb(t.surface))
                    .border_1()
                    .border_color(gpui_rgb(t.border))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(gpui_rgb(t.muted))
                            .child("START TIMED SESSION"),
                    )
                    .child(quick_row),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(10.0))
                    .child(kpi_card("Inhibitor", inhibitor_text, inhibitor_sub))
                    .child(kpi_card(
                        "Block Mode",
                        mode_text.to_string(),
                        mode_sub.to_string(),
                    ))
                    .child(kpi_card("Battery", bat_text, bat_sub)),
            )
    }

    fn render_toggle_pill(
        &self,
        id: &'static str,
        checked: bool,
        on_toggle: impl Fn(&mut Self, &gpui::ClickEvent, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let bg = if checked {
            gpui_rgb(t.accent)
        } else {
            gpui_rgb(t.surface_elevated)
        };
        let border = if checked {
            gpui_rgb(t.accent)
        } else {
            gpui_rgb(t.border)
        };
        let fg = if checked {
            gpui_rgb(t.accent_foreground)
        } else {
            gpui_rgb(t.muted)
        };
        div()
            .id(id)
            .px(px(12.0))
            .py(px(5.0))
            .rounded(px(99.0))
            .bg(bg)
            .border_1()
            .border_color(border)
            .text_size(px(11.5))
            .font_family(MONO_FONT)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg)
            .cursor_pointer()
            .on_click(cx.listener(on_toggle))
            .child(if checked { "ON" } else { "OFF" })
    }

    fn render_settings_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let settings = self
            .snapshot
            .as_ref()
            .map(|s| s.settings.clone())
            .unwrap_or_default();
        let battery_status = self.snapshot.as_ref().map(|s| &s.battery);

        let section_header = |title: &str| {
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(gpui_rgb(t.muted))
                .px(px(4.0))
                .child(title.to_uppercase())
        };

        let row_shell = |label: &str, desc: &str, control: gpui::AnyElement| {
            div()
                .w_full()
                .px(px(14.0))
                .py(px(11.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(14.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .flex_1()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(gpui_rgb(t.foreground))
                                .child(label.to_string()),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(gpui_rgb(t.muted))
                                .child(desc.to_string()),
                        ),
                )
                .child(control)
        };

        let divider = || {
            div()
                .w_full()
                .h(px(1.0))
                .bg(gpui_rgb(t.border))
        };

        // Duration preset buttons for defaultSessionDuration
        let default_durs: &[Option<u32>] = &[None, Some(15), Some(30), Some(60), Some(120), Some(240)];
        let mut dur_pills = div().flex().flex_wrap().gap(px(5.0));
        for &opt in default_durs {
            let active = settings.default_session_duration == opt;
            let text = match opt {
                None => "Indef".to_string(),
                Some(m) => format_duration_chip(m),
            };
            let id = match opt {
                None => "def-dur-none".to_string(),
                Some(m) => format!("def-dur-{m}"),
            };
            dur_pills = dur_pills.child(
                div()
                    .id(SharedString::from(id))
                    .px(px(9.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(if active {
                        gpui_rgb(t.accent)
                    } else {
                        gpui_rgb(t.surface_elevated)
                    })
                    .text_color(if active {
                        gpui_rgb(t.accent_foreground)
                    } else {
                        gpui_rgb(t.foreground)
                    })
                    .text_size(px(11.5))
                    .font_family(MONO_FONT)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_patch(
                            SettingsPatch {
                                default_session_duration: Some(opt),
                                ..Default::default()
                            },
                            "Saved default duration",
                            cx,
                        );
                    }))
                    .child(text),
            );
        }

        // Quick duration presets
        let quick_sets: &[(&str, &[u32])] = &[
            ("15, 30, 60, 120", &[15, 30, 60, 120]),
            ("10, 20, 45, 90", &[10, 20, 45, 90]),
            ("15, 30, 60, 120, 240", &[15, 30, 60, 120, 240]),
        ];
        let mut quick_set_row = div().flex().flex_wrap().gap(px(5.0));
        for (idx, (label, set)) in quick_sets.iter().enumerate() {
            let active = settings.quick_session_durations.as_slice() == *set;
            let vec_val = set.to_vec();
            quick_set_row = quick_set_row.child(
                div()
                    .id(SharedString::from(format!("qset-{idx}")))
                    .px(px(9.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(if active {
                        gpui_rgb(t.accent)
                    } else {
                        gpui_rgb(t.surface_elevated)
                    })
                    .text_color(if active {
                        gpui_rgb(t.accent_foreground)
                    } else {
                        gpui_rgb(t.foreground)
                    })
                    .text_size(px(11.0))
                    .font_family(MONO_FONT)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_patch(
                            SettingsPatch {
                                quick_session_durations: Some(vec_val.clone()),
                                ..Default::default()
                            },
                            "Updated quick session chips",
                            cx,
                        );
                    }))
                    .child(*label),
            );
        }

        // Battery threshold selector
        let thresholds: &[u8] = &[0, 5, 10, 15, 20, 25, 30];
        let mut bat_pills = div().flex().flex_wrap().gap(px(5.0));
        for &th in thresholds {
            let active = settings.battery_threshold == th;
            let label = if th == 0 {
                "Off".to_string()
            } else {
                format!("{th}%")
            };
            bat_pills = bat_pills.child(
                div()
                    .id(SharedString::from(format!("bat-{th}")))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(if active {
                        gpui_rgb(t.accent)
                    } else {
                        gpui_rgb(t.surface_elevated)
                    })
                    .text_color(if active {
                        gpui_rgb(t.accent_foreground)
                    } else {
                        gpui_rgb(t.foreground)
                    })
                    .text_size(px(11.5))
                    .font_family(MONO_FONT)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_patch(
                            SettingsPatch {
                                battery_threshold: Some(th),
                                ..Default::default()
                            },
                            if th == 0 {
                                "Battery auto-stop disabled"
                            } else {
                                "Updated battery threshold"
                            },
                            cx,
                        );
                    }))
                    .child(label),
            );
        }

        // Sleep block mode buttons
        let mode_btn = |mode: SleepBlockMode, label: &'static str, cx: &mut Context<Self>| {
            let active = settings.sleep_block_mode == mode;
            div()
                .id(SharedString::from(format!("mode-{}", mode.as_str())))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(if active {
                    gpui_rgb(t.accent)
                } else {
                    gpui_rgb(t.surface_elevated)
                })
                .text_color(if active {
                    gpui_rgb(t.accent_foreground)
                } else {
                    gpui_rgb(t.foreground)
                })
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.update_patch(
                        SettingsPatch {
                            sleep_block_mode: Some(mode),
                            ..Default::default()
                        },
                        "Updated sleep block mode",
                        cx,
                    );
                }))
                .child(label)
        };

        let bat_monitor_line = match battery_status {
            Some(b) => match b.state {
                BatteryMonitorKind::Disabled => {
                    "Auto-disable is off. Battery charge is not enforcing stop.".to_string()
                }
                BatteryMonitorKind::Inactive => {
                    "Waiting — starts enforcing once sleep prevention is active.".to_string()
                }
                BatteryMonitorKind::AcPower => {
                    "Plugged into AC power — auto-stop paused until on battery.".to_string()
                }
                BatteryMonitorKind::Sample => {
                    let p = b
                        .current
                        .as_ref()
                        .map(|s| s.percent)
                        .or(b.hardware_percent)
                        .unwrap_or(0);
                    format!(
                        "Active on battery ({p}%) — auto-stops at ≤ {}%.",
                        settings.battery_threshold
                    )
                }
                BatteryMonitorKind::Unavailable => {
                    "No system battery detected (desktop power).".to_string()
                }
            },
            None => "Connecting to amphetamined...".to_string(),
        };

        let launch_next = !settings.launch_at_login;
        let effective_active = self.snapshot.as_ref().is_some_and(|s| s.effective_active);
        let prevent_next = !effective_active;
        let lid_next = !settings.prevent_lid_sleep;

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(section_header("General"))
                    .child(
                        div()
                            .rounded(px(10.0))
                            .bg(gpui_rgb(t.surface))
                            .border_1()
                            .border_color(gpui_rgb(t.border))
                            .flex()
                            .flex_col()
                            .child(row_shell(
                                "Launch at Login",
                                "Start amphetamined automatically on desktop login.",
                                self.render_toggle_pill(
                                    "toggle-launch-login",
                                    settings.launch_at_login,
                                    move |this, _, _, cx| {
                                        this.update_patch(
                                            SettingsPatch {
                                                launch_at_login: Some(launch_next),
                                                ..Default::default()
                                            },
                                            if launch_next {
                                                "Enabled launch at login"
                                            } else {
                                                "Disabled launch at login"
                                            },
                                            cx,
                                        );
                                    },
                                    cx,
                                )
                                .into_any_element(),
                            ))
                            .child(divider())
                            .child(row_shell(
                                "Prevent Sleep",
                                "Keep awake until toggled off (turning off also cancels any active session).",
                                self.render_toggle_pill(
                                    "toggle-prevent-sleep",
                                    effective_active,
                                    move |this, _, _, cx| {
                                        this.send_cmd(
                                            IpcRequest::SetPreventSleep {
                                                enabled: prevent_next,
                                            },
                                            Some(if prevent_next {
                                                "Prevent sleep enabled"
                                            } else {
                                                "Sleep prevention stopped"
                                            }),
                                            cx,
                                        );
                                    },
                                    cx,
                                )
                                .into_any_element(),
                            ))
                            .child(divider())
                            .child(row_shell(
                                "Hyprland Keybind",
                                "Bind amphetamine-ctl toggle in ~/.config/hypr/bindings.conf.",
                                div()
                                    .px(px(9.0))
                                    .py(px(4.0))
                                    .rounded(px(6.0))
                                    .bg(gpui_rgb(t.surface_elevated))
                                    .border_1()
                                    .border_color(gpui_rgb(t.border))
                                    .text_size(px(11.5))
                                    .font_family(MONO_FONT)
                                    .text_color(gpui_rgb(t.foreground))
                                    .child(settings.effective_shortcut().to_string())
                                    .into_any_element(),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(section_header("Session"))
                    .child(
                        div()
                            .rounded(px(10.0))
                            .bg(gpui_rgb(t.surface))
                            .border_1()
                            .border_color(gpui_rgb(t.border))
                            .flex()
                            .flex_col()
                            .child(row_shell(
                                "Default Duration",
                                "Saved preference for new sessions (does not cancel active sessions).",
                                dur_pills.into_any_element(),
                            ))
                            .child(divider())
                            .child(row_shell(
                                "Quick Session Chips",
                                "Presets shown in the Omarchy bar popup and Session tab.",
                                quick_set_row.into_any_element(),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(section_header("Power"))
                    .child(
                        div()
                            .rounded(px(10.0))
                            .bg(gpui_rgb(t.surface))
                            .border_1()
                            .border_color(gpui_rgb(t.border))
                            .flex()
                            .flex_col()
                            .child(row_shell(
                                "Sleep Block Mode",
                                settings.sleep_block_mode.description(),
                                div()
                                    .flex()
                                    .gap(px(6.0))
                                    .child(mode_btn(
                                        SleepBlockMode::PreventDisplaySleep,
                                        "Keep Display On",
                                        cx,
                                    ))
                                    .child(mode_btn(
                                        SleepBlockMode::PreventAppSuspension,
                                        "Allow Display Sleep",
                                        cx,
                                    ))
                                    .into_any_element(),
                            ))
                            .child(divider())
                            .child(row_shell(
                                "Prevent Lid-Close Sleep",
                                "Also inhibit handle-lid-switch so closing the laptop lid keeps it awake.",
                                self.render_toggle_pill(
                                    "toggle-lid-sleep",
                                    settings.prevent_lid_sleep,
                                    move |this, _, _, cx| {
                                        this.update_patch(
                                            SettingsPatch {
                                                prevent_lid_sleep: Some(lid_next),
                                                ..Default::default()
                                            },
                                            if lid_next {
                                                "Lid-close sleep inhibition enabled"
                                            } else {
                                                "Lid-close sleep inhibition disabled"
                                            },
                                            cx,
                                        );
                                    },
                                    cx,
                                )
                                .into_any_element(),
                            ))
                            .child(divider())
                            .child(row_shell(
                                "Low-Battery Auto-Disable",
                                "Automatically stop sleep prevention when battery drops to threshold.",
                                bat_pills.into_any_element(),
                            ))
                            .child(divider())
                            .child(
                                div()
                                    .px(px(14.0))
                                    .py(px(10.0))
                                    .text_size(px(11.5))
                                    .text_color(gpui_rgb(t.muted))
                                    .child(format!("Battery Monitor: {bat_monitor_line}")),
                            ),
                    ),
            )
    }

    fn render_about_view(&self) -> impl IntoElement {
        let t = &self.theme;
        let shortcuts = [
            ("Space", "Toggle sleep prevention"),
            ("1 / 2 / 3", "Switch Session / Settings / About"),
            ("Tab", "Next view"),
            ("E", "Extend active timed session by +15m"),
            ("C", "Cancel active session"),
            ("M", "Switch display / system sleep block mode"),
            ("R", "Refresh status and reload Omarchy theme"),
            ("Q / Esc", "Quit"),
        ];

        let mut shortcut_list = div().flex().flex_col().gap(px(6.0));
        for (k, desc) in shortcuts {
            shortcut_list = shortcut_list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(gpui_rgb(t.surface_elevated))
                            .border_1()
                            .border_color(gpui_rgb(t.border))
                            .font_family(MONO_FONT)
                            .text_size(px(11.0))
                            .text_color(gpui_rgb(t.accent))
                            .child(k),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(gpui_rgb(t.muted))
                            .child(desc),
                    ),
            );
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .p(px(20.0))
                    .rounded(px(12.0))
                    .bg(gpui_rgb(t.surface))
                    .border_1()
                    .border_color(gpui_rgb(t.border))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(20.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(gpui_rgb(t.foreground))
                            .child(format!("Amphetamine v{APP_VERSION}")),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(gpui_rgb(t.accent))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Do one thing and do it best."),
                    )
                    .child(
                        div()
                            .pt(px(4.0))
                            .text_size(px(12.5))
                            .text_color(gpui_rgb(t.muted))
                            .child(
                                "Native Rust + GPUI + Quickshell keep-awake utility for ARM64 Linux and Omarchy. Powered by systemd-inhibit, Omarchy idle integration, and direct Linux power_supply telemetry.",
                            ),
                    )
                    .child(
                        div()
                            .pt(px(6.0))
                            .text_size(px(11.5))
                            .text_color(gpui_rgb(t.muted))
                            .child(
                                "Inspired by iworkforces/Amphetamine · MIT License · github.com/sh1neiNouzen86/Amphetamine",
                            ),
                    ),
            )
            .child(
                div()
                    .p(px(16.0))
                    .rounded(px(12.0))
                    .bg(gpui_rgb(t.surface))
                    .border_1()
                    .border_color(gpui_rgb(t.border))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(gpui_rgb(t.muted))
                            .child("KEYBOARD SHORTCUTS"),
                    )
                    .child(shortcut_list),
            )
    }
}

impl Render for AmphetamineApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let body = match self.active_tab {
            AppTab::Session => self.render_session_view(cx).into_any_element(),
            AppTab::Settings => self.render_settings_view(cx).into_any_element(),
            AppTab::About => self.render_about_view().into_any_element(),
        };

        let mut content = div()
            .id("scroll-content")
            .flex_1()
            .w_full()
            .overflow_y_scroll()
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(12.0));

        if let Some(ref err) = self.error_message {
            content = content.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(gpui_rgba(t.red, 28))
                    .border_1()
                    .border_color(gpui_rgba(t.red, 120))
                    .text_size(px(12.0))
                    .text_color(gpui_rgb(t.red))
                    .child(err.clone()),
            );
        } else if let Some(ref toast) = self.status_toast {
            content = content.child(
                div()
                    .px(px(12.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(gpui_rgba(t.green, 24))
                    .border_1()
                    .border_color(gpui_rgba(t.green, 90))
                    .text_size(px(12.0))
                    .text_color(gpui_rgb(t.green))
                    .child(toast.clone()),
            );
        }

        content = content.child(body);

        div()
            .key_context("AmphetamineApp")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|_, _: &QuitApp, _, cx| cx.quit()))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| {
                this.active_tab = this.active_tab.next();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &PrevTab, _, cx| {
                this.active_tab = this.active_tab.prev();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &TabSession, _, cx| {
                this.active_tab = AppTab::Session;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &TabSettings, _, cx| {
                this.active_tab = AppTab::Settings;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &TabAbout, _, cx| {
                this.active_tab = AppTab::About;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleActive, _, cx| {
                this.send_cmd(IpcRequest::Toggle, None, cx);
            }))
            .on_action(cx.listener(|this, _: &CancelActiveSession, _, cx| {
                this.send_cmd(IpcRequest::CancelSession, Some("Session cancelled"), cx);
            }))
            .on_action(cx.listener(|this, _: &ExtendActiveSession, _, cx| {
                this.send_cmd(
                    IpcRequest::ExtendSession {
                        additional_minutes: 15,
                    },
                    Some("Extended session by +15m"),
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &ToggleBlockMode, _, cx| {
                let current = this
                    .snapshot
                    .as_ref()
                    .map(|s| s.settings.sleep_block_mode)
                    .unwrap_or_default();
                let next = match current {
                    SleepBlockMode::PreventDisplaySleep => SleepBlockMode::PreventAppSuspension,
                    SleepBlockMode::PreventAppSuspension => SleepBlockMode::PreventDisplaySleep,
                };
                this.update_patch(
                    SettingsPatch {
                        sleep_block_mode: Some(next),
                        ..Default::default()
                    },
                    "Switched sleep block mode",
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &RefreshNow, _, cx| {
                this.reload_theme();
                this.send_cmd(IpcRequest::Status, Some("Refreshed"), cx);
            }))
            .size_full()
            .bg(gpui_rgb(t.background))
            .text_color(gpui_rgb(t.foreground))
            .flex()
            .flex_col()
            .child(self.render_header(cx))
            .child(content)
    }
}

fn parse_tab(raw: &str) -> Option<AppTab> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "session" | "home" | "overview" => Some(AppTab::Session),
        "settings" | "prefs" | "preferences" => Some(AppTab::Settings),
        "about" | "info" => Some(AppTab::About),
        _ => None,
    }
}

fn main() {
    let mut initial_tab = AppTab::Session;
    let mut theme_override: Option<String> = None;
    let mut socket_path = default_socket_path();

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--tab" => {
                if let Some(v) = args.next()
                    && let Some(tab) = parse_tab(&v)
                {
                    initial_tab = tab;
                }
            }
            "--settings" => initial_tab = AppTab::Settings,
            "--about" => initial_tab = AppTab::About,
            "--theme" => {
                theme_override = args.next();
            }
            "--socket" => {
                if let Some(v) = args.next() {
                    socket_path = PathBuf::from(v);
                }
            }
            "--version" | "-V" => {
                println!("omarchy-amphetamine {APP_VERSION}");
                return;
            }
            "--help" | "-h" => {
                println!(
                    "omarchy-amphetamine {APP_VERSION} — Native GPUI keep-awake companion for Omarchy\n\n\
                     USAGE:\n  \
                       omarchy-amphetamine [--tab session|settings|about] [--theme <name|path>] [--socket <path>]"
                );
                return;
            }
            _ => {}
        }
    }

    application().run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("q", QuitApp, Some("AmphetamineApp")),
            KeyBinding::new("escape", QuitApp, Some("AmphetamineApp")),
            KeyBinding::new("tab", NextTab, Some("AmphetamineApp")),
            KeyBinding::new("shift-tab", PrevTab, Some("AmphetamineApp")),
            KeyBinding::new("1", TabSession, Some("AmphetamineApp")),
            KeyBinding::new("2", TabSettings, Some("AmphetamineApp")),
            KeyBinding::new("3", TabAbout, Some("AmphetamineApp")),
            KeyBinding::new("space", ToggleActive, Some("AmphetamineApp")),
            KeyBinding::new("c", CancelActiveSession, Some("AmphetamineApp")),
            KeyBinding::new("e", ExtendActiveSession, Some("AmphetamineApp")),
            KeyBinding::new("m", ToggleBlockMode, Some("AmphetamineApp")),
            KeyBinding::new("r", RefreshNow, Some("AmphetamineApp")),
        ]);

        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(640.0), px(580.0)), cx);
        let task = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                app_id: Some("omarchy-amphetamine".to_string()),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    AmphetamineApp::new(
                        initial_tab,
                        socket_path.clone(),
                        theme_override.clone(),
                        window,
                        cx,
                    )
                })
            },
        );
        cx.spawn(async move |cx| {
            if let Err(err) = task.await {
                eprintln!("omarchy-amphetamine: open_window failed: {err:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();

        cx.activate(true);
    });
}
