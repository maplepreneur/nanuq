//! Fasting history log, statistics, and contribution-graph data.
//!
//! **Storage layout (hybrid):**
//! - `config.toml` — settings (human-editable)
//! - `state.json` — single live session (tiny, atomic)
//! - `history.db` — append-only log of past fasts (SQLite)
//!
//! SQLite is the right tool for history: incremental inserts, unique keys,
//! and room to grow past a few hundred sessions. JSON remains ideal for the
//! single current session document.
//!
//! On first open, `history.json` (if present) is imported into `history.db`
//! and renamed to `history.json.bak`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, TimeZone, Utc, Weekday};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::config::format_duration_short;
use crate::paths;
use crate::timer::{FastMode, FastSession, SessionPhase};

/// Ignore accidental starts shorter than this.
const MIN_LOG_SECS: u64 = 60;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS fasts (
    id TEXT PRIMARY KEY NOT NULL,
    started_at TEXT NOT NULL,
    ended_at TEXT NOT NULL,
    duration_secs INTEGER NOT NULL,
    mode TEXT NOT NULL,
    target_duration_secs INTEGER,
    goal_met INTEGER NOT NULL CHECK (goal_met IN (0, 1))
);
CREATE INDEX IF NOT EXISTS idx_fasts_started_at ON fasts(started_at);
CREATE INDEX IF NOT EXISTS idx_fasts_ended_at ON fasts(ended_at);
"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FastLogEntry {
    /// Stable id (started_at millis) for dedupe / UI.
    pub id: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub duration_secs: u64,
    pub mode: FastMode,
    pub target_duration_secs: Option<u64>,
    /// Timed target reached, or free fast ended intentionally.
    pub goal_met: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FastHistory {
    pub entries: Vec<FastLogEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct FastStats {
    pub total_fasts: u64,
    pub total_duration_secs: u64,
    pub longest_secs: u64,
    pub average_secs: u64,
    pub current_streak_days: u64,
    pub best_streak_days: u64,
    pub goals_met: u64,
    pub timed_fasts: u64,
    pub free_fasts: u64,
    pub last_7d_secs: u64,
    pub last_30d_secs: u64,
}

/// One day cell in the contribution graph (local calendar date).
#[derive(Debug, Clone, Copy)]
pub struct ContribDay {
    pub date: NaiveDate,
    /// Total seconds of fasting overlapping this local day.
    pub seconds: u64,
    /// 0 = empty … 4 = highest intensity.
    pub level: u8,
}

impl FastHistory {
    /// Load from the default SQLite path (migrating legacy JSON once).
    pub fn load() -> Result<Self> {
        Self::load_at(&paths::history_db_path()?)
    }

    /// Load from an explicit database path (used by tests).
    pub fn load_at(db_path: &Path) -> Result<Self> {
        let conn = open_db(db_path)?;
        // Migrate sibling history.json next to the db when present.
        if let Some(parent) = db_path.parent() {
            let json = parent.join("history.json");
            if json.is_file() {
                migrate_json_into(&conn, &json)?;
            }
        }
        let mut entries = load_all(&conn)?;
        entries.sort_by(|a, b| b.ended_at.cmp(&a.ended_at).then(b.started_at.cmp(&a.started_at)));
        Ok(Self { entries })
    }

    /// Persist the in-memory list to the default database (full replace).
    /// Used after clear / bulk edits.
    pub fn save(&self) -> Result<()> {
        self.save_at(&paths::history_db_path()?)
    }

    pub fn save_at(&self, db_path: &Path) -> Result<()> {
        let conn = open_db(db_path)?;
        let tx = conn.unchecked_transaction().context("begin history txn")?;
        tx.execute("DELETE FROM fasts", []).context("clear fasts")?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO fasts
                     (id, started_at, ended_at, duration_secs, mode, target_duration_secs, goal_met)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )
                .context("prepare insert")?;
            for e in &self.entries {
                stmt.execute(params![
                    e.id,
                    e.started_at.to_rfc3339(),
                    e.ended_at.to_rfc3339(),
                    e.duration_secs as i64,
                    mode_to_str(e.mode),
                    e.target_duration_secs.map(|v| v as i64),
                    e.goal_met as i64,
                ])
                .with_context(|| format!("insert fast {}", e.id))?;
            }
        }
        tx.commit().context("commit history save")?;
        Ok(())
    }

    pub fn contains_start(&self, started_at: DateTime<Utc>) -> bool {
        let id = entry_id(started_at);
        self.entries
            .iter()
            .any(|e| e.id == id || e.started_at == started_at)
    }

    /// Append a log entry if new and long enough. Returns true when accepted
    /// into the in-memory list (caller should `save` or use `record_session`).
    pub fn record_entry(&mut self, entry: FastLogEntry) -> bool {
        if entry.duration_secs < MIN_LOG_SECS {
            return false;
        }
        if self.contains_start(entry.started_at) {
            return false;
        }
        self.entries.insert(0, entry);
        true
    }

    /// Insert one entry into SQLite if new. Updates `self.entries` on success.
    pub fn insert_persistent(&mut self, entry: FastLogEntry, db_path: &Path) -> Result<bool> {
        if entry.duration_secs < MIN_LOG_SECS {
            return Ok(false);
        }
        if self.contains_start(entry.started_at) {
            return Ok(false);
        }
        let conn = open_db(db_path)?;
        let inserted = insert_entry(&conn, &entry)?;
        if inserted {
            self.entries.insert(0, entry);
        }
        Ok(inserted)
    }

    pub fn stats(&self) -> FastStats {
        let mut s = FastStats::default();
        s.total_fasts = self.entries.len() as u64;
        if self.entries.is_empty() {
            return s;
        }

        let now = Utc::now();
        let week_ago = now - Duration::days(7);
        let month_ago = now - Duration::days(30);

        let mut total = 0u64;
        let mut longest = 0u64;
        for e in &self.entries {
            total = total.saturating_add(e.duration_secs);
            longest = longest.max(e.duration_secs);
            if e.goal_met {
                s.goals_met += 1;
            }
            match e.mode {
                FastMode::Countdown => s.timed_fasts += 1,
                FastMode::CountUp => s.free_fasts += 1,
            }
            s.last_7d_secs = s
                .last_7d_secs
                .saturating_add(overlap_secs(e.started_at, e.ended_at, week_ago, now));
            s.last_30d_secs = s
                .last_30d_secs
                .saturating_add(overlap_secs(e.started_at, e.ended_at, month_ago, now));
        }
        s.total_duration_secs = total;
        s.longest_secs = longest;
        s.average_secs = total / s.total_fasts.max(1);

        let day_map = self.seconds_by_local_day();
        let (current, best) = compute_streaks(&day_map);
        s.current_streak_days = current;
        s.best_streak_days = best;
        s
    }

    /// Seconds of fasting that fall on each local calendar day.
    pub fn seconds_by_local_day(&self) -> HashMap<NaiveDate, u64> {
        let mut map: HashMap<NaiveDate, u64> = HashMap::new();
        for e in &self.entries {
            accumulate_local_days(&mut map, e.started_at, e.ended_at);
        }
        map
    }

    /// GitHub-style grid: `weeks` full weeks ending this week (local).
    pub fn contribution_grid(&self, weeks: u32) -> Vec<ContribDay> {
        let weeks = weeks.max(1).min(53);
        let day_map = self.seconds_by_local_day();
        let today = Local::now().date_naive();

        let days_to_sat = match today.weekday() {
            Weekday::Sun => 6,
            Weekday::Mon => 5,
            Weekday::Tue => 4,
            Weekday::Wed => 3,
            Weekday::Thu => 2,
            Weekday::Fri => 1,
            Weekday::Sat => 0,
        };
        let grid_end = today + Duration::days(days_to_sat);
        let total_days = (weeks as i64) * 7;
        let grid_start = grid_end - Duration::days(total_days - 1);

        let mut cells = Vec::with_capacity(total_days as usize);
        let mut d = grid_start;
        while d <= grid_end {
            let secs = day_map.get(&d).copied().unwrap_or(0);
            cells.push(ContribDay {
                date: d,
                seconds: secs,
                level: intensity_level(secs),
            });
            d += Duration::days(1);
        }
        cells
    }

    pub fn recent(&self, limit: usize) -> &[FastLogEntry] {
        let n = self.entries.len().min(limit);
        &self.entries[..n]
    }
}

/// Record the current session into history (if eligible). Safe to call multiple times.
pub fn record_session(session: &FastSession, ended_at: DateTime<Utc>) -> Result<bool> {
    record_session_at(session, ended_at, &paths::history_db_path()?)
}

pub fn record_session_at(
    session: &FastSession,
    ended_at: DateTime<Utc>,
    db_path: &Path,
) -> Result<bool> {
    let Some(started_at) = session.started_at else {
        return Ok(false);
    };
    if session.phase == SessionPhase::Idle {
        return Ok(false);
    }

    let end = if ended_at < started_at {
        started_at
    } else {
        ended_at
    };
    let duration_secs = end
        .signed_duration_since(started_at)
        .num_seconds()
        .max(0) as u64;

    let goal_met = match session.mode {
        FastMode::Countdown => {
            let target = session.target_duration_secs.unwrap_or(0);
            session.phase == SessionPhase::Completed || (target > 0 && duration_secs >= target)
        }
        FastMode::CountUp => true,
    };

    let entry = FastLogEntry {
        id: entry_id(started_at),
        started_at,
        ended_at: end,
        duration_secs,
        mode: session.mode,
        target_duration_secs: session.target_duration_secs,
        goal_met,
    };

    let mut hist = FastHistory::load_at(db_path).unwrap_or_default();
    let inserted = hist.insert_persistent(entry, db_path)?;
    if inserted {
        info!(
            "history: logged {} fast ({})",
            match session.mode {
                FastMode::CountUp => "free",
                FastMode::Countdown => "timed",
            },
            format_duration_short(duration_secs)
        );
    }
    Ok(inserted)
}

/// Best-effort record; logs warnings instead of failing the caller.
pub fn record_session_best_effort(session: &FastSession, ended_at: DateTime<Utc>) {
    match record_session(session, ended_at) {
        Ok(true) => {}
        Ok(false) => {}
        Err(e) => warn!("could not save fasting history: {e}"),
    }
}

// ── SQLite helpers ──────────────────────────────────────────────

fn open_db(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create history dir {}", parent.display()))?;
    }
    let conn = Connection::open(path)
        .with_context(|| format!("open history db {}", path.display()))?;
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")
        .context("pragma")?;
    conn.execute_batch(SCHEMA).context("init schema")?;
    Ok(conn)
}

fn load_all(conn: &Connection) -> Result<Vec<FastLogEntry>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, started_at, ended_at, duration_secs, mode, target_duration_secs, goal_met
             FROM fasts
             ORDER BY ended_at DESC, started_at DESC",
        )
        .context("prepare select")?;
    let rows = stmt
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let started: String = row.get(1)?;
            let ended: String = row.get(2)?;
            let duration: i64 = row.get(3)?;
            let mode: String = row.get(4)?;
            let target: Option<i64> = row.get(5)?;
            let goal: i64 = row.get(6)?;
            Ok((id, started, ended, duration, mode, target, goal))
        })
        .context("query fasts")?;

    let mut out = Vec::new();
    for row in rows {
        let (id, started, ended, duration, mode, target, goal) = row.context("row")?;
        let started_at = parse_dt(&started).with_context(|| format!("started_at {started}"))?;
        let ended_at = parse_dt(&ended).with_context(|| format!("ended_at {ended}"))?;
        let mode = mode_from_str(&mode)?;
        out.push(FastLogEntry {
            id,
            started_at,
            ended_at,
            duration_secs: duration.max(0) as u64,
            mode,
            target_duration_secs: target.map(|v| v.max(0) as u64),
            goal_met: goal != 0,
        });
    }
    Ok(out)
}

fn insert_entry(conn: &Connection, e: &FastLogEntry) -> Result<bool> {
    let changed = conn
        .execute(
            "INSERT OR IGNORE INTO fasts
             (id, started_at, ended_at, duration_secs, mode, target_duration_secs, goal_met)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                e.id,
                e.started_at.to_rfc3339(),
                e.ended_at.to_rfc3339(),
                e.duration_secs as i64,
                mode_to_str(e.mode),
                e.target_duration_secs.map(|v| v as i64),
                e.goal_met as i64,
            ],
        )
        .context("insert or ignore fast")?;
    Ok(changed > 0)
}

/// Import legacy `history.json` into an open DB, then rename the JSON to `.bak`.
fn migrate_json_into(conn: &Connection, json_path: &Path) -> Result<()> {
    let text = fs::read_to_string(json_path)
        .with_context(|| format!("read legacy {}", json_path.display()))?;
    if text.trim().is_empty() {
        rename_legacy(json_path)?;
        return Ok(());
    }

    #[derive(Deserialize)]
    struct Legacy {
        #[serde(default)]
        entries: Vec<FastLogEntry>,
    }

    let legacy: Legacy = serde_json::from_str(&text).context("parse legacy history.json")?;
    let mut imported = 0u32;
    for e in legacy.entries {
        if e.duration_secs < MIN_LOG_SECS {
            continue;
        }
        if insert_entry(conn, &e)? {
            imported += 1;
        }
    }
    info!(
        "migrated {imported} fasting log(s) from {} → SQLite",
        json_path.display()
    );
    rename_legacy(json_path)?;
    Ok(())
}

fn rename_legacy(json_path: &Path) -> Result<()> {
    let bak = legacy_backup_path(json_path);
    match fs::rename(json_path, &bak) {
        Ok(()) => info!("legacy history kept as {}", bak.display()),
        Err(e) => warn!("could not rename legacy history: {e}"),
    }
    Ok(())
}

fn legacy_backup_path(json_path: &Path) -> PathBuf {
    let mut bak = json_path.as_os_str().to_os_string();
    bak.push(".bak");
    PathBuf::from(bak)
}

fn parse_dt(s: &str) -> Result<DateTime<Utc>> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(dt.with_timezone(&Utc));
    }
    // chrono's serde sometimes used without offset in older files
    if let Ok(dt) = s.parse::<DateTime<Utc>>() {
        return Ok(dt);
    }
    bail!("unrecognized datetime: {s}")
}

fn mode_to_str(mode: FastMode) -> &'static str {
    match mode {
        FastMode::CountUp => "count_up",
        FastMode::Countdown => "countdown",
    }
}

fn mode_from_str(s: &str) -> Result<FastMode> {
    match s {
        "count_up" => Ok(FastMode::CountUp),
        "countdown" => Ok(FastMode::Countdown),
        other => bail!("unknown fast mode: {other}"),
    }
}

fn entry_id(started_at: DateTime<Utc>) -> String {
    format!("{}", started_at.timestamp_millis())
}

fn intensity_level(seconds: u64) -> u8 {
    const H: u64 = 3600;
    if seconds == 0 {
        0
    } else if seconds < 12 * H {
        1
    } else if seconds < 16 * H {
        2
    } else if seconds < 20 * H {
        3
    } else {
        4
    }
}

fn overlap_secs(
    a0: DateTime<Utc>,
    a1: DateTime<Utc>,
    b0: DateTime<Utc>,
    b1: DateTime<Utc>,
) -> u64 {
    let start = a0.max(b0);
    let end = a1.min(b1);
    if end <= start {
        0
    } else {
        end.signed_duration_since(start).num_seconds().max(0) as u64
    }
}

fn accumulate_local_days(
    map: &mut HashMap<NaiveDate, u64>,
    started_at: DateTime<Utc>,
    ended_at: DateTime<Utc>,
) {
    if ended_at <= started_at {
        return;
    }
    let start_local = started_at.with_timezone(&Local);
    let end_local = ended_at.with_timezone(&Local);

    let mut day = start_local.date_naive();
    let last_day = end_local.date_naive();

    while day <= last_day {
        let Some(ds_utc) = local_midnight_utc(day) else {
            day += Duration::days(1);
            continue;
        };
        let Some(de_utc) = local_midnight_utc(day + Duration::days(1)) else {
            day += Duration::days(1);
            continue;
        };

        let secs = overlap_secs(started_at, ended_at, ds_utc, de_utc);
        if secs > 0 {
            *map.entry(day).or_insert(0) = map.get(&day).copied().unwrap_or(0).saturating_add(secs);
        }
        day += Duration::days(1);
    }
}

fn local_midnight_utc(day: NaiveDate) -> Option<DateTime<Utc>> {
    let naive = day.and_hms_opt(0, 0, 0)?;
    match Local.from_local_datetime(&naive) {
        chrono::LocalResult::Single(dt) | chrono::LocalResult::Ambiguous(dt, _) => {
            Some(dt.with_timezone(&Utc))
        }
        chrono::LocalResult::None => None,
    }
}

fn compute_streaks(day_map: &HashMap<NaiveDate, u64>) -> (u64, u64) {
    if day_map.is_empty() {
        return (0, 0);
    }

    let today = Local::now().date_naive();
    let mut current = 0u64;
    let mut cursor = today;
    if day_map.get(&today).copied().unwrap_or(0) == 0 {
        cursor = today - Duration::days(1);
    }
    loop {
        if day_map.get(&cursor).copied().unwrap_or(0) > 0 {
            current += 1;
            cursor -= Duration::days(1);
        } else {
            break;
        }
    }

    let mut dates: Vec<NaiveDate> = day_map
        .iter()
        .filter(|(_, s)| **s > 0)
        .map(|(d, _)| *d)
        .collect();
    dates.sort_unstable();

    let mut best = 0u64;
    let mut run = 0u64;
    let mut prev: Option<NaiveDate> = None;
    for d in dates {
        run = match prev {
            Some(p) if d == p + Duration::days(1) => run + 1,
            _ => 1,
        };
        best = best.max(run);
        prev = Some(d);
    }

    (current, best)
}

impl FastLogEntry {
    pub fn title_line(&self) -> String {
        let kind = match self.mode {
            FastMode::CountUp => "Free fast".to_string(),
            FastMode::Countdown => {
                if let Some(t) = self.target_duration_secs {
                    format!("{} timed", format_duration_short(t))
                } else {
                    "Timed fast".into()
                }
            }
        };
        let status = if self.goal_met { "✓" } else { "stopped early" };
        format!("{kind} · {status}")
    }

    pub fn subtitle_line(&self) -> String {
        let local_start: DateTime<Local> = self.started_at.with_timezone(&Local);
        let local_end: DateTime<Local> = self.ended_at.with_timezone(&Local);
        let when = if local_start.date_naive() == local_end.date_naive() {
            format!(
                "{} · {}–{}",
                local_start.format("%a %b %-d, %Y"),
                local_start.format("%H:%M"),
                local_end.format("%H:%M"),
            )
        } else {
            format!(
                "{} {} → {} {}",
                local_start.format("%b %-d"),
                local_start.format("%H:%M"),
                local_end.format("%b %-d"),
                local_end.format("%H:%M"),
            )
        };
        format!("{} · {}", format_duration_short(self.duration_secs), when)
    }
}

/// Human summary lines for the stats group.
pub fn stats_rows(stats: &FastStats) -> Vec<(&'static str, String)> {
    vec![
        ("Total fasts", format!("{}", stats.total_fasts)),
        (
            "Total time fasting",
            format_duration_long(stats.total_duration_secs),
        ),
        (
            "Longest fast",
            if stats.longest_secs > 0 {
                format_duration_long(stats.longest_secs)
            } else {
                "—".into()
            },
        ),
        (
            "Average length",
            if stats.total_fasts > 0 {
                format_duration_long(stats.average_secs)
            } else {
                "—".into()
            },
        ),
        ("Current streak", format_days(stats.current_streak_days)),
        ("Best streak", format_days(stats.best_streak_days)),
        ("Last 7 days", format_duration_long(stats.last_7d_secs)),
        ("Last 30 days", format_duration_long(stats.last_30d_secs)),
        (
            "Goals met",
            if stats.timed_fasts + stats.free_fasts > 0 {
                format!(
                    "{} of {} ({})",
                    stats.goals_met,
                    stats.total_fasts,
                    if stats.total_fasts > 0 {
                        format!("{}%", (stats.goals_met * 100) / stats.total_fasts)
                    } else {
                        "0%".into()
                    }
                )
            } else {
                "—".into()
            },
        ),
        (
            "Free / timed",
            format!("{} / {}", stats.free_fasts, stats.timed_fasts),
        ),
    ]
}

fn format_days(n: u64) -> String {
    match n {
        0 => "—".into(),
        1 => "1 day".into(),
        n => format!("{n} days"),
    }
}

/// Longer-form duration for stats (includes days when useful).
pub fn format_duration_long(secs: u64) -> String {
    let d = secs / 86_400;
    let h = (secs % 86_400) / 3600;
    let m = (secs % 3600) / 60;
    if d > 0 {
        if h > 0 {
            format!("{d}d {h}h")
        } else {
            format!("{d}d")
        }
    } else if h > 0 && m > 0 {
        format!("{h}h {m}m")
    } else if h > 0 {
        format!("{h}h")
    } else if m > 0 {
        format!("{m}m")
    } else if secs > 0 {
        format!("{secs}s")
    } else {
        "—".into()
    }
}

/// Month labels for the contribution graph (index into weeks from the left).
pub fn month_labels(cells: &[ContribDay], weeks: u32) -> Vec<(u32, String)> {
    if cells.is_empty() {
        return Vec::new();
    }
    let mut labels = Vec::new();
    let mut last_month = 0u32;
    for (i, cell) in cells.iter().enumerate() {
        if i % 7 != 0 {
            continue;
        }
        let week_idx = (i / 7) as u32;
        if week_idx >= weeks {
            break;
        }
        let m = cell.date.month();
        if m != last_month {
            last_month = m;
            labels.push((week_idx, cell.date.format("%b").to_string()));
        }
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_db() -> PathBuf {
        let n = TEST_SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("nanuq-history-test-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("history.db")
    }

    fn sample_entry(hours_ago: i64, duration_h: u64, mode: FastMode, goal: bool) -> FastLogEntry {
        let started = Utc::now() - Duration::hours(hours_ago);
        let ended = started + Duration::hours(duration_h as i64);
        FastLogEntry {
            id: entry_id(started),
            started_at: started,
            ended_at: ended,
            duration_secs: duration_h * 3600,
            mode,
            target_duration_secs: if mode == FastMode::Countdown {
                Some(duration_h * 3600)
            } else {
                None
            },
            goal_met: goal,
        }
    }

    #[test]
    fn intensity_thresholds() {
        assert_eq!(intensity_level(0), 0);
        assert_eq!(intensity_level(3600), 1);
        assert_eq!(intensity_level(12 * 3600), 2);
        assert_eq!(intensity_level(16 * 3600), 3);
        assert_eq!(intensity_level(24 * 3600), 4);
    }

    #[test]
    fn record_dedupes_by_start() {
        let start = Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap();
        let end = start + Duration::hours(16);
        let mut hist = FastHistory::default();
        let e = FastLogEntry {
            id: entry_id(start),
            started_at: start,
            ended_at: end,
            duration_secs: 16 * 3600,
            mode: FastMode::Countdown,
            target_duration_secs: Some(16 * 3600),
            goal_met: true,
        };
        assert!(hist.record_entry(e.clone()));
        assert!(!hist.record_entry(e));
        assert_eq!(hist.entries.len(), 1);
    }

    #[test]
    fn multi_day_fast_fills_contribution_days() {
        let start = Utc.with_ymd_and_hms(2026, 7, 1, 18, 0, 0).unwrap();
        let end = start + Duration::hours(36);
        let mut map = HashMap::new();
        accumulate_local_days(&mut map, start, end);
        assert!(map.len() >= 2, "days={:?}", map.keys().collect::<Vec<_>>());
        let total: u64 = map.values().sum();
        assert!((total as i64 - 36 * 3600).abs() < 2, "total={total}");
    }

    #[test]
    fn streak_counts_consecutive_days() {
        let mut map = HashMap::new();
        let today = Local::now().date_naive();
        for i in 0..5 {
            map.insert(today - Duration::days(i), 8 * 3600);
        }
        map.insert(today - Duration::days(10), 8 * 3600);
        let (current, best) = compute_streaks(&map);
        assert_eq!(current, 5);
        assert!(best >= 5);
    }

    #[test]
    fn short_fasts_not_logged() {
        let mut hist = FastHistory::default();
        let start = Utc::now() - Duration::seconds(30);
        let e = FastLogEntry {
            id: entry_id(start),
            started_at: start,
            ended_at: Utc::now(),
            duration_secs: 30,
            mode: FastMode::CountUp,
            target_duration_secs: None,
            goal_met: true,
        };
        assert!(!hist.record_entry(e));
    }

    #[test]
    fn sqlite_roundtrip_and_dedupe() {
        let db = temp_db();
        let mut hist = FastHistory::default();
        let e1 = sample_entry(48, 16, FastMode::Countdown, true);
        let e2 = sample_entry(24, 12, FastMode::CountUp, true);
        assert!(hist.insert_persistent(e1.clone(), &db).unwrap());
        assert!(hist.insert_persistent(e2.clone(), &db).unwrap());
        // Duplicate start must not insert again.
        assert!(!hist.insert_persistent(e1, &db).unwrap());

        let loaded = FastHistory::load_at(&db).unwrap();
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.stats().total_fasts, 2);
        assert_eq!(loaded.stats().timed_fasts, 1);
        assert_eq!(loaded.stats().free_fasts, 1);
        assert_eq!(loaded.stats().longest_secs, 16 * 3600);

        // Full replace save (clear one entry)
        let mut trimmed = loaded;
        trimmed.entries.truncate(1);
        trimmed.save_at(&db).unwrap();
        let again = FastHistory::load_at(&db).unwrap();
        assert_eq!(again.entries.len(), 1);
    }

    #[test]
    fn sqlite_migrates_legacy_json() {
        let db = temp_db();
        let dir = db.parent().unwrap();
        let json_path = dir.join("history.json");

        let start = Utc.with_ymd_and_hms(2026, 6, 1, 8, 0, 0).unwrap();
        let end = start + Duration::hours(18);
        let legacy = FastHistory {
            entries: vec![FastLogEntry {
                id: entry_id(start),
                started_at: start,
                ended_at: end,
                duration_secs: 18 * 3600,
                mode: FastMode::Countdown,
                target_duration_secs: Some(18 * 3600),
                goal_met: true,
            }],
        };
        fs::write(&json_path, serde_json::to_string_pretty(&legacy).unwrap()).unwrap();

        let loaded = FastHistory::load_at(&db).unwrap();
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].duration_secs, 18 * 3600);
        assert!(!json_path.exists(), "legacy json should be renamed");
        assert!(dir.join("history.json.bak").exists());

        // Second load does not duplicate
        let loaded2 = FastHistory::load_at(&db).unwrap();
        assert_eq!(loaded2.entries.len(), 1);
    }

    #[test]
    fn record_session_writes_sqlite() {
        let db = temp_db();
        let start = Utc::now() - Duration::hours(16);
        let mut session = FastSession::default();
        session.phase = SessionPhase::Completed;
        session.mode = FastMode::Countdown;
        session.started_at = Some(start);
        session.target_duration_secs = Some(16 * 3600);
        session.completed_notified = true;

        assert!(record_session_at(&session, start + Duration::hours(16), &db).unwrap());
        assert!(!record_session_at(&session, start + Duration::hours(16), &db).unwrap());

        let hist = FastHistory::load_at(&db).unwrap();
        assert_eq!(hist.entries.len(), 1);
        assert!(hist.entries[0].goal_met);
    }

    #[test]
    fn clear_via_save_empties_db() {
        let db = temp_db();
        let mut hist = FastHistory::default();
        assert!(hist
            .insert_persistent(sample_entry(10, 16, FastMode::Countdown, true), &db)
            .unwrap());
        hist.entries.clear();
        hist.save_at(&db).unwrap();
        assert!(FastHistory::load_at(&db).unwrap().entries.is_empty());
    }
}
