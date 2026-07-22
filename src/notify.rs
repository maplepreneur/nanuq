use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::thread;

use anyhow::{Context, Result};
use notify_rust::Notification;
use rodio::{Decoder, OutputStream, Sink};
use tracing::{info, warn};

use crate::config::Config;
use crate::paths;

pub fn celebrate_completion(config: &Config, duration_secs: u64) {
    let hours = duration_secs / 3600;
    let mins = (duration_secs % 3600) / 60;
    let body = if hours > 0 {
        format!("You completed a {hours}h {mins}m fast. Well done!")
    } else {
        format!("You completed a {mins}m fast. Well done!")
    };

    if config.notifications_enabled {
        if let Err(e) = Notification::new()
            .summary("Nanuq — Fast complete!")
            .body(&body)
            .icon(paths::APP_ID)
            .appname(paths::APP_NAME)
            .timeout(10_000)
            .show()
        {
            warn!("notification failed: {e}");
        }
    }

    if config.sound_enabled {
        let path = resolve_sound_path(config);
        let volume = config.sound_volume;
        if let Some(path) = path {
            thread::spawn(move || {
                if let Err(e) = play_sound(&path, volume) {
                    warn!("sound playback failed: {e}");
                }
            });
        } else {
            warn!("celebration sound not found");
        }
    }
}

fn resolve_sound_path(config: &Config) -> Option<PathBuf> {
    if let Some(custom) = &config.sound_path {
        if custom.is_file() {
            return Some(custom.clone());
        }
        warn!("custom sound missing: {}", custom.display());
    }
    paths::bundled_sound_path()
}

fn play_sound(path: &PathBuf, volume: f32) -> Result<()> {
    info!("playing celebration sound: {}", path.display());
    let (_stream, handle) =
        OutputStream::try_default().context("open audio output stream")?;
    let sink = Sink::try_new(&handle).context("create audio sink")?;
    sink.set_volume(volume.clamp(0.0, 1.0));
    let file = File::open(path).with_context(|| format!("open sound {}", path.display()))?;
    let source = Decoder::new(BufReader::new(file)).context("decode sound")?;
    sink.append(source);
    sink.sleep_until_end();
    Ok(())
}

/// Play the celebration sound immediately (settings “Test sound”).
pub fn test_sound(config: &Config) {
    if let Some(path) = resolve_sound_path(config) {
        let volume = config.sound_volume;
        thread::spawn(move || {
            if let Err(e) = play_sound(&path, volume) {
                warn!("test sound failed: {e}");
            }
        });
    } else {
        warn!("no sound file available for test");
    }
}
