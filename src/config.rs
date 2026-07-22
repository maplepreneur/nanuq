use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::paths;

/// Default timed-fast presets: 12h, 16h, 18h, 20h, 24h.
const DEFAULT_PRESETS: [u64; 5] = [12 * 3600, 16 * 3600, 18 * 3600, 20 * 3600, 24 * 3600];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Default countdown duration in seconds (used by "Start timed fast").
    pub default_duration_secs: u64,
    /// Quick-start presets shown in the tray menu (seconds).
    pub presets_secs: Vec<u64>,
    pub sound_enabled: bool,
    /// 0.0 – 1.0
    pub sound_volume: f32,
    /// Optional override path for the celebration sound.
    pub sound_path: Option<PathBuf>,
    pub notifications_enabled: bool,
    pub autostart: bool,
    pub tray_show_seconds: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default_duration_secs: 16 * 3600,
            presets_secs: DEFAULT_PRESETS.to_vec(),
            sound_enabled: true,
            sound_volume: 1.0,
            sound_path: None,
            notifications_enabled: true,
            // On by default so active fasts resume after reboot (tray + alerts).
            autostart: true,
            tray_show_seconds: false,
        }
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        let path = paths::config_path()?;
        if !path.exists() {
            let cfg = Self::default();
            cfg.save()?;
            return Ok(cfg);
        }
        let text = fs::read_to_string(&path)
            .with_context(|| format!("read config {}", path.display()))?;
        let mut cfg: Self = toml::from_str(&text).context("parse config.toml")?;
        cfg.sanitize();
        Ok(cfg)
    }

    pub fn save(&self) -> Result<()> {
        let path = paths::config_path()?;
        let text = toml::to_string_pretty(self).context("serialize config")?;
        fs::write(&path, text).with_context(|| format!("write config {}", path.display()))?;
        Ok(())
    }

    fn sanitize(&mut self) {
        if self.default_duration_secs == 0 {
            self.default_duration_secs = 16 * 3600;
        }
        if self.presets_secs.is_empty() {
            self.presets_secs = DEFAULT_PRESETS.to_vec();
        }
        self.presets_secs.retain(|&s| s > 0);
        self.sound_volume = self.sound_volume.clamp(0.0, 1.0);
    }

    pub fn apply_autostart(&self) -> Result<()> {
        let desktop = paths::autostart_desktop_path()?;
        if self.autostart {
            let exe = std::env::current_exe()
                .ok()
                .and_then(|p| p.into_os_string().into_string().ok())
                .unwrap_or_else(|| "nanuq".into());
            // --background: restore timer in tray after login without opening Settings.
            let contents = format!(
                r#"[Desktop Entry]
Type=Application
Name=Nanuq: Fasting Timer & Tracker
Comment=Canadian fasting tracker — resumes your fast after login
Exec={exe} --background
Icon=ca.voxelnorth.Nanuq
Terminal=false
Categories=Utility;GTK;
Keywords=nanuq;fasting;fast;timer;tracker;
X-GNOME-Autostart-enabled=true
X-GNOME-Autostart-Delay=3
"#
            );
            fs::write(&desktop, contents)
                .with_context(|| format!("write autostart {}", desktop.display()))?;
        } else if desktop.exists() {
            fs::remove_file(&desktop)
                .with_context(|| format!("remove autostart {}", desktop.display()))?;
        }
        Ok(())
    }
}

/// Format a duration for UI (e.g. "16h", "16h 30m", "45m").
pub fn format_duration_short(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 && m > 0 {
        format!("{h}h {m}m")
    } else if h > 0 {
        format!("{h}h")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{secs}s")
    }
}

/// Format elapsed/remaining for tray: "5h 12m" or "5h 12m 03s".
pub fn format_hms(secs: u64, show_seconds: bool) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if show_seconds {
        if h > 0 {
            format!("{h}h {m:02}m {s:02}s")
        } else {
            format!("{m}m {s:02}s")
        }
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}
