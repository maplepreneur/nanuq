use std::path::PathBuf;

use anyhow::{Context, Result};

pub const APP_ID: &str = "ca.voxelnorth.Nanuq";
pub const APP_NAME: &str = "Nanuq";

pub fn config_dir() -> Result<PathBuf> {
    let dir = dirs::config_dir()
        .context("could not resolve XDG config directory")?
        .join("nanuq");
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    Ok(dir)
}

pub fn config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("config.toml"))
}

pub fn state_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("state.json"))
}

/// Legacy JSON history (migrated once into SQLite, then renamed to `.bak`).
#[allow(dead_code)]
pub fn history_json_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("history.json"))
}

/// Primary fasting history store (SQLite).
pub fn history_db_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("history.db"))
}

pub fn autostart_desktop_path() -> Result<PathBuf> {
    let dir = dirs::config_dir()
        .context("could not resolve XDG config directory")?
        .join("autostart");
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    Ok(dir.join("ca.voxelnorth.Nanuq.desktop"))
}

/// Search order for bundled assets (sounds, icons).
pub fn asset_search_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            roots.push(dir.to_path_buf());
            roots.push(dir.join("assets"));
            // cargo run: target/debug -> project root
            if let Some(target) = dir.parent() {
                if let Some(root) = target.parent() {
                    roots.push(root.join("assets"));
                    roots.push(root.to_path_buf());
                }
            }
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd.join("assets"));
        roots.push(cwd);
    }

    roots.push(PathBuf::from("/usr/share/nanuq"));
    roots.push(PathBuf::from("/usr/local/share/nanuq"));

    roots
}

pub fn find_asset(relative: &str) -> Option<PathBuf> {
    for root in asset_search_roots() {
        let candidate = root.join(relative);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn bundled_sound_path() -> Option<PathBuf> {
    find_asset("sounds/ta-da.wav")
        .or_else(|| find_asset("assets/sounds/ta-da.wav"))
        .or_else(|| {
            dirs::data_local_dir()
                .map(|d| d.join("nanuq/sounds/ta-da.wav"))
                .filter(|p| p.is_file())
        })
        .or_else(|| {
            dirs::data_dir()
                .map(|d| d.join("nanuq/sounds/ta-da.wav"))
                .filter(|p| p.is_file())
        })
}
