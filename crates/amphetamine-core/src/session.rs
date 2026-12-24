use serde::{Deserialize, Serialize};

pub const MAX_SESSION_DURATION_MINUTES: u32 = 1440;
pub const MS_PER_MINUTE: i64 = 60_000;

/// Pure domain rule: effective sleep prevention is active if either standing user intent
/// (`prevent_sleep`) is enabled OR a live session is running.
pub fn is_effectively_active(prevent_sleep: bool, session_active: bool) -> bool {
    prevent_sleep || session_active
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionError {
    InvalidDuration,
    DurationLimitExceeded,
    InvalidAdditionalMinutes,
    Idle,
    Indefinite,
    Expired,
}

impl SessionError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::InvalidDuration => "Duration must be a whole number of minutes (1–1440).",
            Self::DurationLimitExceeded => "Duration cannot exceed 24 hours.",
            Self::InvalidAdditionalMinutes => "Extension must be a positive number of minutes.",
            Self::Idle => "No active session to extend.",
            Self::Indefinite => "Indefinite sessions cannot be extended.",
            Self::Expired => "Session has already expired.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatus {
    pub is_running: bool,
    pub started_at_unix_ms: Option<i64>,
    pub expires_at_unix_ms: Option<i64>,
    pub remaining_seconds: Option<u64>,
    pub duration_minutes: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum InternalState {
    Idle,
    Indefinite {
        started_at_unix_ms: i64,
    },
    Timed {
        started_at_unix_ms: i64,
        expires_at_unix_ms: i64,
        duration_minutes: u32,
    },
}

/// Wall-clock anchored session state machine. Remaining time stays honest across system sleep.
#[derive(Debug, Clone)]
pub struct SessionEngine {
    state: InternalState,
}

impl Default for SessionEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionEngine {
    pub fn new() -> Self {
        Self {
            state: InternalState::Idle,
        }
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.state, InternalState::Idle)
    }

    pub fn is_timed(&self) -> bool {
        matches!(self.state, InternalState::Timed { .. })
    }

    pub fn start(
        &mut self,
        duration_minutes: Option<u32>,
        now_ms: i64,
    ) -> Result<SessionStatus, SessionError> {
        match duration_minutes {
            None => {
                self.state = InternalState::Indefinite {
                    started_at_unix_ms: now_ms,
                };
            }
            Some(0) => return Err(SessionError::InvalidDuration),
            Some(m) if m > MAX_SESSION_DURATION_MINUTES => {
                return Err(SessionError::DurationLimitExceeded);
            }
            Some(m) => {
                let duration_ms = (m as i64) * MS_PER_MINUTE;
                self.state = InternalState::Timed {
                    started_at_unix_ms: now_ms,
                    expires_at_unix_ms: now_ms.saturating_add(duration_ms),
                    duration_minutes: m,
                };
            }
        }
        Ok(self.status(now_ms))
    }

    pub fn extend(
        &mut self,
        additional_minutes: u32,
        now_ms: i64,
    ) -> Result<SessionStatus, SessionError> {
        if additional_minutes == 0 {
            return Err(SessionError::InvalidAdditionalMinutes);
        }
        match self.state {
            InternalState::Idle => Err(SessionError::Idle),
            InternalState::Indefinite { .. } => Err(SessionError::Indefinite),
            InternalState::Timed {
                started_at_unix_ms,
                expires_at_unix_ms,
                duration_minutes,
            } => {
                if expires_at_unix_ms <= now_ms {
                    self.state = InternalState::Idle;
                    return Err(SessionError::Expired);
                }
                let next_duration = duration_minutes.saturating_add(additional_minutes);
                if next_duration > MAX_SESSION_DURATION_MINUTES {
                    return Err(SessionError::DurationLimitExceeded);
                }
                let next_expires =
                    expires_at_unix_ms.saturating_add((additional_minutes as i64) * MS_PER_MINUTE);
                self.state = InternalState::Timed {
                    started_at_unix_ms,
                    expires_at_unix_ms: next_expires,
                    duration_minutes: next_duration,
                };
                Ok(self.status(now_ms))
            }
        }
    }

    pub fn cancel(&mut self) -> SessionStatus {
        self.state = InternalState::Idle;
        SessionStatus::default()
    }

    /// Reconciles wall-clock expiry (including after system resume). Returns `true` if a timed
    /// session expired on this call.
    pub fn check_expiry(&mut self, now_ms: i64) -> bool {
        if let InternalState::Timed {
            expires_at_unix_ms, ..
        } = self.state
            && now_ms >= expires_at_unix_ms
        {
            self.state = InternalState::Idle;
            return true;
        }
        false
    }

    pub fn status(&self, now_ms: i64) -> SessionStatus {
        match self.state {
            InternalState::Idle => SessionStatus::default(),
            InternalState::Indefinite { started_at_unix_ms } => SessionStatus {
                is_running: true,
                started_at_unix_ms: Some(started_at_unix_ms),
                expires_at_unix_ms: None,
                remaining_seconds: None,
                duration_minutes: None,
            },
            InternalState::Timed {
                started_at_unix_ms,
                expires_at_unix_ms,
                duration_minutes,
            } => {
                let remaining_ms = (expires_at_unix_ms - now_ms).max(0);
                SessionStatus {
                    is_running: true,
                    started_at_unix_ms: Some(started_at_unix_ms),
                    expires_at_unix_ms: Some(expires_at_unix_ms),
                    remaining_seconds: Some((remaining_ms / 1000) as u64),
                    duration_minutes: Some(duration_minutes),
                }
            }
        }
    }
}

pub fn format_duration_chip(minutes: u32) -> String {
    if minutes >= 60 && minutes.is_multiple_of(60) {
        format!("{}h", minutes / 60)
    } else if minutes >= 60 {
        format!("{}h {}m", minutes / 60, minutes % 60)
    } else {
        format!("{minutes}m")
    }
}

pub fn format_remaining_hms(remaining_seconds: u64) -> String {
    let hours = remaining_seconds / 3600;
    let mins = (remaining_seconds % 3600) / 60;
    let secs = remaining_seconds % 60;
    if hours > 0 {
        format!("{hours}h {mins:02}m {secs:02}s")
    } else if mins > 0 {
        format!("{mins}m {secs:02}s")
    } else {
        format!("{secs}s")
    }
}

pub fn format_remaining_compact(remaining_seconds: u64) -> String {
    let total_mins = remaining_seconds.div_ceil(60);
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if hours > 0 && mins > 0 {
        format!("{hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h")
    } else if remaining_seconds < 60 {
        format!("{remaining_seconds}s")
    } else {
        format!("{total_mins}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_active_follows_union_rule() {
        assert!(!is_effectively_active(false, false));
        assert!(is_effectively_active(true, false));
        assert!(is_effectively_active(false, true));
        assert!(is_effectively_active(true, true));
    }

    #[test]
    fn timed_session_lifecycle_and_extension() {
        let mut engine = SessionEngine::new();
        let t0 = 1_700_000_000_000;

        let st = engine.start(Some(30), t0).unwrap();
        assert!(st.is_running);
        assert_eq!(st.duration_minutes, Some(30));
        assert_eq!(st.remaining_seconds, Some(1800));

        // Extend by 15 minutes at +5 minutes
        let t1 = t0 + 5 * MS_PER_MINUTE;
        let ext = engine.extend(15, t1).unwrap();
        assert_eq!(ext.duration_minutes, Some(45));
        assert_eq!(ext.remaining_seconds, Some(40 * 60));

        // Not expired yet at +44m
        assert!(!engine.check_expiry(t0 + 44 * MS_PER_MINUTE));
        assert!(engine.is_active());

        // Expires at +45m
        assert!(engine.check_expiry(t0 + 45 * MS_PER_MINUTE));
        assert!(!engine.is_active());
    }

    #[test]
    fn rejects_over_24h_start_and_extend() {
        let mut engine = SessionEngine::new();
        let t0 = 1_700_000_000_000;
        assert_eq!(
            engine.start(Some(1441), t0),
            Err(SessionError::DurationLimitExceeded)
        );
        assert_eq!(engine.start(Some(0), t0), Err(SessionError::InvalidDuration));

        engine.start(Some(1430), t0).unwrap();
        assert_eq!(
            engine.extend(15, t0 + 1000),
            Err(SessionError::DurationLimitExceeded)
        );
    }

    #[test]
    fn indefinite_session_cannot_extend_and_cancels_cleanly() {
        let mut engine = SessionEngine::new();
        let t0 = 1_700_000_000_000;
        let st = engine.start(None, t0).unwrap();
        assert!(st.is_running);
        assert_eq!(st.remaining_seconds, None);
        assert_eq!(engine.extend(15, t0 + 1000), Err(SessionError::Indefinite));

        let cancelled = engine.cancel();
        assert!(!cancelled.is_running);
        assert!(!engine.is_active());
    }
}
