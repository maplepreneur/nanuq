//! Durable session persistence under `~/.config/nanuq/state.json`.
//!
//! Timers are wall-clock based (`started_at` UTC). Elapsed/remaining time is
//! recomputed on load, so a reboot or power-off does not lose progress as long
//! as this file was written when the fast started.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};
use chrono::Utc;
use tracing::{info, warn};

use crate::paths;
use crate::timer::{FastMode, FastSession, SessionPhase};

pub fn load_session() -> Result<FastSession> {
    let path = paths::state_path()?;
    if !path.exists() {
        return Ok(FastSession::default());
    }
    let text =
        fs::read_to_string(&path).with_context(|| format!("read state {}", path.display()))?;
    if text.trim().is_empty() {
        warn!("state file empty; starting idle");
        return Ok(FastSession::default());
    }
    let mut session: FastSession =
        serde_json::from_str(&text).context("parse state.json")?;
    sanitize_loaded(&mut session);
    Ok(session)
}

/// Write session state atomically and flush to disk.
///
/// Uses `state.json.tmp` → `fsync` → rename over `state.json` so a crash or
/// power loss mid-write cannot leave a truncated file.
pub fn save_session(session: &FastSession) -> Result<()> {
    let path = paths::state_path()?;
    let dir = path
        .parent()
        .map(Path::to_path_buf)
        .context("state path has no parent")?;
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;

    let tmp = dir.join("state.json.tmp");
    let text = serde_json::to_string_pretty(session).context("serialize state")?;

    {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .with_context(|| format!("open temp state {}", tmp.display()))?;
        file.write_all(text.as_bytes())
            .with_context(|| format!("write temp state {}", tmp.display()))?;
        file.write_all(b"\n").ok();
        file.sync_all().context("fsync temp state")?;
    }

    // fsync the directory after rename for stronger durability on some filesystems.
    fs::rename(&tmp, &path).with_context(|| {
        format!(
            "rename {} → {}",
            tmp.display(),
            path.display()
        )
    })?;
    if let Ok(dir_file) = File::open(&dir) {
        let _ = dir_file.sync_all();
    }

    Ok(())
}

/// Apply wall-clock catch-up after load (e.g. PC was off during a countdown).
/// Returns whether the phase changed (e.g. Active → Completed).
pub fn catch_up(session: &mut FastSession) -> bool {
    let now = Utc::now();
    let changed = session.poll_completion(now);
    if changed {
        info!(
            "session completed while Nanuq was not running (elapsed since start)"
        );
    }
    changed
}

fn sanitize_loaded(session: &mut FastSession) {
    // Idle sessions should not carry a start time.
    if session.phase == SessionPhase::Idle {
        session.started_at = None;
        session.target_duration_secs = None;
        session.completed_notified = false;
        return;
    }

    // Active/Completed without started_at is invalid → idle.
    if session.started_at.is_none() {
        warn!("state missing started_at; resetting to idle");
        *session = FastSession::default();
        return;
    }

    // Countdown without a target is invalid.
    if session.mode == FastMode::Countdown && session.target_duration_secs.unwrap_or(0) == 0 {
        warn!("countdown state missing target; resetting to idle");
        *session = FastSession::default();
        return;
    }

    // Reject absurd future starts (bad clock / corrupt file).
    if let Some(start) = session.started_at {
        let now = Utc::now();
        if start > now + chrono::Duration::minutes(5) {
            warn!(
                "started_at is in the future ({start}); clock skew or corrupt state — resetting"
            );
            *session = FastSession::default();
        }
    }
}

/// Validate that a saved file can be reloaded (used by tests and diagnostics).
#[cfg(test)]
pub fn roundtrip(session: &FastSession) -> Result<FastSession> {
    let text = serde_json::to_string(session)?;
    let back: FastSession = serde_json::from_str(&text)?;
    Ok(back)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone, Utc};
    use crate::timer::{FastMode, SessionPhase};

    #[test]
    fn roundtrip_active_countdown() {
        let mut s = FastSession::default();
        s.start_countdown(16 * 3600);
        let back = roundtrip(&s).unwrap();
        assert_eq!(back.phase, SessionPhase::Active);
        assert_eq!(back.mode, FastMode::Countdown);
        assert_eq!(back.target_duration_secs, Some(16 * 3600));
        assert!(back.started_at.is_some());
    }

    #[test]
    fn reboot_mid_countdown_completes_on_catch_up() {
        // Fast started 20h ago for a 16h target — finished while PC was off.
        let start = Utc.with_ymd_and_hms(2026, 7, 20, 8, 0, 0).unwrap();
        let mut s = FastSession {
            phase: SessionPhase::Active,
            mode: FastMode::Countdown,
            started_at: Some(start),
            target_duration_secs: Some(16 * 3600),
            completed_notified: false,
        };
        // Simulate "now" 20 hours later without calling Utc::now in catch_up —
        // use poll_completion directly with fixed now.
        let now = start + Duration::hours(20);
        assert!(s.poll_completion(now));
        assert_eq!(s.phase, SessionPhase::Completed);
        assert!(s.needs_celebration());
        assert_eq!(s.elapsed_secs(now), 20 * 3600);
    }

    #[test]
    fn reboot_mid_count_up_preserves_elapsed() {
        let start = Utc.with_ymd_and_hms(2026, 7, 21, 6, 0, 0).unwrap();
        let s = FastSession {
            phase: SessionPhase::Active,
            mode: FastMode::CountUp,
            started_at: Some(start),
            target_duration_secs: None,
            completed_notified: false,
        };
        let after_reboot = start + Duration::hours(14) + Duration::minutes(30);
        assert_eq!(s.elapsed_secs(after_reboot), 14 * 3600 + 30 * 60);
        assert_eq!(s.phase, SessionPhase::Active);
    }

    #[test]
    fn save_load_via_paths_roundtrip() {
        // Use a dedicated temp config dir via env is hard; test pure JSON durability.
        let mut s = FastSession::default();
        s.start_count_up();
        let start = s.started_at;
        let json = serde_json::to_string_pretty(&s).unwrap();
        let back: FastSession = serde_json::from_str(&json).unwrap();
        assert_eq!(back.started_at, start);
        assert_eq!(back.phase, SessionPhase::Active);
    }

    #[test]
    fn sanitize_rejects_future_start() {
        let mut s = FastSession {
            phase: SessionPhase::Active,
            mode: FastMode::CountUp,
            started_at: Some(Utc::now() + Duration::hours(2)),
            target_duration_secs: None,
            completed_notified: false,
        };
        sanitize_loaded(&mut s);
        assert_eq!(s.phase, SessionPhase::Idle);
    }
}
