use chrono::{DateTime, Duration, Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::config::format_hms;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FastMode {
    CountUp,
    Countdown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionPhase {
    Idle,
    Active,
    Completed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FastSession {
    pub phase: SessionPhase,
    pub mode: FastMode,
    /// Wall-clock start (UTC) — when the fast began (e.g. last meal finished).
    pub started_at: Option<DateTime<Utc>>,
    /// Target duration for countdown mode (seconds).
    pub target_duration_secs: Option<u64>,
    /// Whether completion notification/sound already fired.
    pub completed_notified: bool,
}

impl Default for FastSession {
    fn default() -> Self {
        Self {
            phase: SessionPhase::Idle,
            mode: FastMode::CountUp,
            started_at: None,
            target_duration_secs: None,
            completed_notified: false,
        }
    }
}

impl FastSession {
    pub fn start_count_up(&mut self) {
        self.start_count_up_at(Utc::now());
    }

    pub fn start_count_up_at(&mut self, started_at: DateTime<Utc>) {
        *self = Self {
            phase: SessionPhase::Active,
            mode: FastMode::CountUp,
            started_at: Some(clamp_start(started_at)),
            target_duration_secs: None,
            completed_notified: false,
        };
    }

    pub fn start_countdown(&mut self, target_secs: u64) {
        self.start_countdown_at(target_secs, Utc::now());
    }

    pub fn start_countdown_at(&mut self, target_secs: u64, started_at: DateTime<Utc>) {
        *self = Self {
            phase: SessionPhase::Active,
            mode: FastMode::Countdown,
            started_at: Some(clamp_start(started_at)),
            target_duration_secs: Some(target_secs.max(1)),
            completed_notified: false,
        };
        // If the chosen start already puts us past the target, mark complete.
        let _ = self.poll_completion(Utc::now());
    }

    /// Change when the current fast started (e.g. “I actually finished eating an hour ago”).
    /// Returns `false` if there is no session to edit.
    pub fn set_started_at(&mut self, started_at: DateTime<Utc>) -> bool {
        if self.phase == SessionPhase::Idle || self.started_at.is_none() {
            return false;
        }
        self.started_at = Some(clamp_start(started_at));
        // Re-evaluate countdown completion against the new start.
        match self.mode {
            FastMode::Countdown => {
                let now = Utc::now();
                let target = self.target_duration_secs.unwrap_or(0);
                if self.elapsed_secs(now) >= target {
                    self.phase = SessionPhase::Completed;
                    // Allow celebration if they hadn't been notified for this completion.
                    // If already notified for a previous completion, keep that flag;
                    // if they move from Active → Completed, celebrate.
                } else {
                    // Pushed start later or lengthened remaining → back to active.
                    self.phase = SessionPhase::Active;
                    self.completed_notified = false;
                }
            }
            FastMode::CountUp => {
                self.phase = SessionPhase::Active;
            }
        }
        true
    }

    pub fn stop(&mut self) {
        *self = Self::default();
    }

    pub fn is_active(&self) -> bool {
        self.phase == SessionPhase::Active
    }

    /// Active or completed (has a meaningful start time to edit).
    pub fn has_start_time(&self) -> bool {
        self.phase != SessionPhase::Idle && self.started_at.is_some()
    }

    pub fn elapsed_secs(&self, now: DateTime<Utc>) -> u64 {
        match self.started_at {
            Some(start) if self.phase != SessionPhase::Idle => {
                let d = now.signed_duration_since(start);
                d.num_seconds().max(0) as u64
            }
            _ => 0,
        }
    }

    pub fn remaining_secs(&self, now: DateTime<Utc>) -> Option<u64> {
        if self.mode != FastMode::Countdown || self.phase == SessionPhase::Idle {
            return None;
        }
        let target = self.target_duration_secs?;
        let elapsed = self.elapsed_secs(now);
        Some(target.saturating_sub(elapsed))
    }

    /// Advance phase if countdown has finished. Returns true when newly completed.
    pub fn poll_completion(&mut self, now: DateTime<Utc>) -> bool {
        if self.phase != SessionPhase::Active || self.mode != FastMode::Countdown {
            return false;
        }
        let Some(target) = self.target_duration_secs else {
            return false;
        };
        if self.elapsed_secs(now) >= target {
            self.phase = SessionPhase::Completed;
            true
        } else {
            false
        }
    }

    pub fn needs_celebration(&self) -> bool {
        self.phase == SessionPhase::Completed && !self.completed_notified
    }

    pub fn mark_notified(&mut self) {
        self.completed_notified = true;
    }

    pub fn tray_title(&self, show_seconds: bool) -> String {
        let now = Utc::now();
        match self.phase {
            SessionPhase::Idle => "Nanuq".into(),
            SessionPhase::Active => match self.mode {
                FastMode::CountUp => {
                    let e = format_hms(self.elapsed_secs(now), show_seconds);
                    format!("Nanuq · {e}")
                }
                FastMode::Countdown => {
                    let left = self.remaining_secs(now).unwrap_or(0);
                    let e = format_hms(left, show_seconds);
                    format!("Nanuq · {e} left")
                }
            },
            SessionPhase::Completed => "Nanuq · Complete!".into(),
        }
    }

    /// Compact text for the panel next to the tray icon (Ayatana label).
    /// Empty when idle so only the polar-bear icon shows.
    pub fn tray_label(&self, show_seconds: bool) -> String {
        let now = Utc::now();
        match self.phase {
            SessionPhase::Idle => String::new(),
            SessionPhase::Active => match self.mode {
                FastMode::CountUp => format_hms(self.elapsed_secs(now), show_seconds),
                FastMode::Countdown => {
                    let left = self.remaining_secs(now).unwrap_or(0);
                    format!("{} left", format_hms(left, show_seconds))
                }
            },
            SessionPhase::Completed => "Done!".into(),
        }
    }

    /// Width guide so the panel doesn't jitter as digits change.
    pub fn tray_label_guide(show_seconds: bool) -> &'static str {
        if show_seconds {
            "99h 99m 99s left"
        } else {
            "99h 99m left"
        }
    }

    pub fn status_line(&self) -> String {
        let now = Utc::now();
        let since = self
            .local_start_label()
            .map(|s| format!(" · since {s}"))
            .unwrap_or_default();
        let until = self
            .local_end_label()
            .map(|s| match self.phase {
                SessionPhase::Completed => format!(" · ended {s}"),
                _ => format!(" · ends {s}"),
            })
            .unwrap_or_default();
        match self.phase {
            SessionPhase::Idle => "Not fasting".into(),
            SessionPhase::Active => match self.mode {
                FastMode::CountUp => {
                    format!(
                        "Free fast · elapsed {}{since}",
                        format_hms(self.elapsed_secs(now), true)
                    )
                }
                FastMode::Countdown => {
                    let target = self.target_duration_secs.unwrap_or(0);
                    format!(
                        "Timed fast · {} left of {}{since}{until}",
                        format_hms(self.remaining_secs(now).unwrap_or(0), true),
                        format_hms(target, false)
                    )
                }
            },
            SessionPhase::Completed => {
                let target = self
                    .target_duration_secs
                    .unwrap_or_else(|| self.elapsed_secs(now));
                format!("Completed · {}{since}{until}", format_hms(target, false))
            }
        }
    }

    pub fn local_start_label(&self) -> Option<String> {
        self.started_at.map(|t| {
            let local: DateTime<Local> = t.with_timezone(&Local);
            local.format("%a %H:%M").to_string()
        })
    }

    /// Planned or actual end instant for timed/completed sessions.
    /// Free (count-up) fasts have no end while active.
    pub fn end_at(&self) -> Option<DateTime<Utc>> {
        let start = self.started_at?;
        match self.phase {
            SessionPhase::Idle => None,
            SessionPhase::Active => match self.mode {
                FastMode::Countdown => {
                    let target = self.target_duration_secs?;
                    Some(start + Duration::seconds(target as i64))
                }
                FastMode::CountUp => None,
            },
            SessionPhase::Completed => {
                let target = self
                    .target_duration_secs
                    .unwrap_or_else(|| self.elapsed_secs(Utc::now()));
                Some(start + Duration::seconds(target as i64))
            }
        }
    }

    /// Local wall-clock label for the end, e.g. `"Thu 07:10"`.
    pub fn local_end_label(&self) -> Option<String> {
        self.end_at().map(|t| {
            let local: DateTime<Local> = t.with_timezone(&Local);
            local.format("%a %H:%M").to_string()
        })
    }

    /// Tray menu line for end time, e.g. `"Ends Thu 07:10"` / `"Ended Thu 07:10"`.
    pub fn tray_end_line(&self) -> Option<String> {
        let label = self.local_end_label()?;
        match self.phase {
            SessionPhase::Active => Some(format!("Ends {label}")),
            SessionPhase::Completed => Some(format!("Ended {label}")),
            SessionPhase::Idle => None,
        }
    }
}

/// Start times must not be in the future (clock skew → clamp to now).
fn clamp_start(started_at: DateTime<Utc>) -> DateTime<Utc> {
    let now = Utc::now();
    if started_at > now {
        now
    } else {
        started_at
    }
}

/// Build a start time from “hours and minutes ago”.
#[allow(dead_code)]
pub fn start_time_from_ago(hours_ago: u64, minutes_ago: u64) -> DateTime<Utc> {
    let total_mins = hours_ago.saturating_mul(60).saturating_add(minutes_ago);
    // Cap at 30 days so a typo can’t create absurd history.
    let total_mins = total_mins.min(30 * 24 * 60);
    Utc::now() - Duration::minutes(total_mins as i64)
}

/// Build a start time from a local calendar date + clock time.
/// Future times are clamped to now (same rule as other start helpers).
pub fn start_time_from_local(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
) -> DateTime<Utc> {
    let Some(naive_date) = chrono::NaiveDate::from_ymd_opt(year, month, day) else {
        return Utc::now();
    };
    let Some(naive_dt) = naive_date.and_hms_opt(hour.min(23), minute.min(59), 0) else {
        return Utc::now();
    };
    let local = match Local.from_local_datetime(&naive_dt) {
        chrono::LocalResult::Single(dt) | chrono::LocalResult::Ambiguous(dt, _) => dt,
        chrono::LocalResult::None => return Utc::now(),
    };
    clamp_start(local.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn count_up_elapsed() {
        let mut s = FastSession::default();
        s.start_count_up();
        let start = s.started_at.unwrap();
        let later = start + Duration::hours(2) + Duration::minutes(15);
        assert_eq!(s.elapsed_secs(later), 2 * 3600 + 15 * 60);
        assert!(s.remaining_secs(later).is_none());
    }

    #[test]
    fn countdown_completes() {
        let mut s = FastSession::default();
        s.start_countdown(3600);
        let start = s.started_at.unwrap();
        assert!(!s.poll_completion(start + Duration::minutes(30)));
        assert_eq!(s.remaining_secs(start + Duration::minutes(30)), Some(1800));
        assert!(s.poll_completion(start + Duration::hours(1)));
        assert_eq!(s.phase, SessionPhase::Completed);
        assert!(s.needs_celebration());
        s.mark_notified();
        assert!(!s.needs_celebration());
    }

    #[test]
    fn wall_clock_not_tick_based() {
        let mut s = FastSession::default();
        let start = Utc.with_ymd_and_hms(2026, 7, 21, 8, 0, 0).unwrap();
        s.phase = SessionPhase::Active;
        s.mode = FastMode::CountUp;
        s.started_at = Some(start);
        let after_sleep = start + Duration::hours(8);
        assert_eq!(s.elapsed_secs(after_sleep), 8 * 3600);
    }

    #[test]
    fn start_countdown_already_elapsed() {
        // 24h timed fast that started 25h ago → immediately completed.
        let start = Utc::now() - Duration::hours(25);
        let mut s = FastSession::default();
        s.start_countdown_at(24 * 3600, start);
        assert_eq!(s.phase, SessionPhase::Completed);
        assert!(s.needs_celebration());
    }

    #[test]
    fn set_started_at_backdates_elapsed() {
        let mut s = FastSession::default();
        s.start_count_up();
        let hour_ago = Utc::now() - Duration::hours(1);
        assert!(s.set_started_at(hour_ago));
        let elapsed = s.elapsed_secs(Utc::now());
        assert!((3500..=3700).contains(&elapsed), "elapsed={elapsed}");
    }

    #[test]
    fn set_started_at_can_complete_countdown() {
        let mut s = FastSession::default();
        s.start_countdown(3600);
        // Backdate to 2 hours ago → 1h target already done.
        assert!(s.set_started_at(Utc::now() - Duration::hours(2)));
        assert_eq!(s.phase, SessionPhase::Completed);
    }

    #[test]
    fn tray_label_idle_is_empty() {
        let s = FastSession::default();
        assert_eq!(s.tray_label(true), "");
        assert_eq!(s.tray_label(false), "");
    }

    #[test]
    fn tray_label_countdown_includes_seconds_when_enabled() {
        let mut s = FastSession::default();
        let start = Utc::now() - Duration::seconds(90);
        s.start_countdown_at(3600, start);
        let with = s.tray_label(true);
        let without = s.tray_label(false);
        assert!(with.contains('s'), "expected seconds in {with}");
        assert!(with.ends_with(" left"), "expected ' left' in {with}");
        assert!(!without.contains('s') || without.starts_with('0'), "no seconds: {without}");
        assert!(without.ends_with(" left"), "expected ' left' in {without}");
    }
}
