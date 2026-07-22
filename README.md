# Nanuq

**Nanuq** (Inuktitut for *polar bear*) is a native Linux fasting tracker for **GNOME** and **Zorin OS**.

Endure the fast. Renew when it’s done.

![Nanuq icon](assets/icons/nanuq.png)

## Features

- **Dash + tray** — launch from the app grid; control from the system tray
- **Free fast (count-up)** — see how long you’ve been fasting
- **Timed fast (countdown)** — set a custom duration or use presets (12h, 16h, 18h, 20h, 24h…)
- **Celebration** — desktop notification + loud bundled ta-da when a countdown finishes
- **Settings** — durations, sound, notifications, autostart
- **History** — contribution graph, streaks, totals, and a log of past free/timed fasts
- **Survives restart & sleep** — wall-clock based session state in `~/.config/nanuq/`

## Requirements

- Linux with **GNOME** (Zorin includes AppIndicator support by default)
- On vanilla GNOME: enable [AppIndicator and KStatusNotifierItem Support](https://extensions.gnome.org/extension/615/appindicator-support/)
- Build packages (Debian/Ubuntu/Zorin):

```bash
sudo apt install build-essential pkg-config \
  libgtk-4-dev libadwaita-1-dev libasound2-dev
```

## Build & run (dev)

```bash
cargo run --release
```

The tray icon appears in the top bar (Zorin) or system tray area. Right-click for the menu.

## Install (user-local)

```bash
./scripts/install-local.sh
```

Then open **Nanuq** from the dash / app grid, or run `nanuq` if `~/.cargo/bin` is on your `PATH`.

## Usage

| Action | How |
|--------|-----|
| Start free fast | Tray → **Start free fast** |
| Start timed fast | Tray → preset or **Custom timed fast…** |
| Stop | Tray → **Stop fast** |
| Settings | Tray → **Settings**, or click the dash icon while running |

Config: `~/.config/nanuq/config.toml`  
Session: `~/.config/nanuq/state.json`  
History: `~/.config/nanuq/history.db` (SQLite; legacy `history.json` is imported once)

### Survives sleep, logout, and reboot

Timers use a **wall-clock start time** saved to disk as soon as you start a fast (atomic write + fsync). Elapsed and remaining time are recomputed when Nanuq starts again — the PC does not need to stay on.

- **Free fast** — after reboot, elapsed time continues from the original start.
- **Timed fast** — if the target finished while the machine was off, Nanuq marks it complete on next launch and plays the celebration (once).
- **Start on login** (Settings → Startup, on by default) relaunches Nanuq in the tray after reboot so you get alerts without opening the app manually.

## Name

**Nanuq** is a single proper word from Inuktitut meaning polar bear — a uniquely Canadian Arctic symbol of strength, endurance, and thriving with little: a natural metaphor for fasting discipline and health.

## License

MIT
