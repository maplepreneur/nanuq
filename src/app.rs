use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::Duration;

use chrono::Utc;
use gtk4::glib;
use gtk4::prelude::*;
use tracing::{error, info, warn};

use crate::config::Config;
use crate::history;
use crate::notify;
use crate::paths;
use crate::settings_ui;
use crate::state;
use crate::timer::{FastSession, SessionPhase};
use crate::tray::{self, TrayCommand, TrayUpdate};

struct Shared {
    config: Config,
    session: FastSession,
    tray_tx: Sender<TrayUpdate>,
}

/// Shared state lives only on the GLib main thread (primary instance).
type SharedRc = Rc<RefCell<Option<Shared>>>;

/// Launch flags parsed from argv before GApplication takes over.
#[derive(Debug, Clone, Copy, Default)]
pub struct LaunchOpts {
    /// Skip opening the settings window on the first activate (login autostart).
    pub background: bool,
}

pub fn run(opts: LaunchOpts) -> glib::ExitCode {
    let app = libadwaita::Application::builder()
        .application_id(paths::APP_ID)
        .build();

    let shared: SharedRc = Rc::new(RefCell::new(None));
    // First activate from autostart should not raise a window; later activates should.
    let suppress_first_window = Rc::new(Cell::new(opts.background));

    // Primary instance only — remote instances never emit startup.
    {
        let shared = Rc::clone(&shared);
        app.connect_startup(move |app| {
            if shared.borrow().is_some() {
                return;
            }

            // Keep the primary alive with no open windows (tray-only).
            // Must NOT be called on remote instances or they hang instead of exiting.
            let hold = app.hold();
            std::mem::forget(hold);

            let config = Config::load().unwrap_or_else(|e| {
                warn!("config load failed ({e}), using defaults");
                Config::default()
            });
            let mut session = state::load_session().unwrap_or_else(|e| {
                warn!("state load failed ({e})");
                FastSession::default()
            });

            // Wall-clock catch-up: countdown may have finished while the PC was off.
            let phase_changed = state::catch_up(&mut session);
            if phase_changed || session.is_active() {
                if let Err(e) = state::save_session(&session) {
                    error!("save restored session: {e}");
                }
            }
            // Log a fast that finished while we were offline (or is still Completed).
            if session.phase == SessionPhase::Completed {
                let ended = session
                    .started_at
                    .zip(session.target_duration_secs)
                    .map(|(start, t)| start + chrono::Duration::seconds(t as i64))
                    .unwrap_or_else(Utc::now);
                history::record_session_best_effort(&session, ended);
            }
            if session.is_active() {
                info!(
                    "restored active fast from disk: {}",
                    session.status_line()
                );
            }

            let (tray_tx, tray_rx) = tray::spawn_tray(session.clone(), config.clone());

            *shared.borrow_mut() = Some(Shared {
                config,
                session,
                tray_tx,
            });

            // Poll tray menu commands.
            {
                let shared = Rc::clone(&shared);
                let app = app.clone();
                let tray_rx = Rc::new(RefCell::new(tray_rx));
                glib::timeout_add_local(Duration::from_millis(150), move || {
                    if let Ok(rx) = tray_rx.try_borrow() {
                        poll_tray_commands(&app, &shared, &rx);
                    }
                    glib::ControlFlow::Continue
                });
            }

            // Timer tick (display + completion); time itself is wall-clock based.
            {
                let shared = Rc::clone(&shared);
                glib::timeout_add_local(Duration::from_secs(1), move || {
                    tick(&shared);
                    glib::ControlFlow::Continue
                });
            }

            // Save on SIGTERM / SIGINT (logout, reboot, kill) so the last known
            // phase is durable even if we transitioned in memory only.
            {
                let shared = Rc::clone(&shared);
                let app_term = app.clone();
                glib::unix_signal_add_local(libc::SIGTERM, move || {
                    info!("SIGTERM — saving session and quitting");
                    with_shared(&shared, |s| {
                        let _ = state::save_session(&s.session);
                        let _ = s.tray_tx.send(TrayUpdate::Shutdown);
                    });
                    app_term.quit();
                    glib::ControlFlow::Break
                });
            }
            {
                let shared = Rc::clone(&shared);
                let app_int = app.clone();
                glib::unix_signal_add_local(libc::SIGINT, move || {
                    info!("SIGINT — saving session and quitting");
                    with_shared(&shared, |s| {
                        let _ = state::save_session(&s.session);
                        let _ = s.tray_tx.send(TrayUpdate::Shutdown);
                    });
                    app_int.quit();
                    glib::ControlFlow::Break
                });
            }

            push_tray(&shared);

            // Celebrate a restored completed session once (e.g. finished overnight).
            if let Some(s) = shared.borrow_mut().as_mut() {
                if s.session.needs_celebration() {
                    let dur = s.session.target_duration_secs.unwrap_or(0);
                    notify::celebrate_completion(&s.config, dur);
                    s.session.mark_notified();
                    if let Err(e) = state::save_session(&s.session) {
                        error!("save after celebration: {e}");
                    }
                }
            }

            info!(
                "Nanuq primary instance ready (session: {})",
                with_shared(&shared, |s| s.session.status_line()).unwrap_or_default()
            );
        });
    }

    // Emitted on primary for every launch (first and subsequent / remote activates).
    {
        let shared = Rc::clone(&shared);
        let suppress_first_window = Rc::clone(&suppress_first_window);
        app.connect_activate(move |app| {
            if shared.borrow().is_none() {
                warn!("activate before startup finished — ignoring");
                return;
            }
            // Autostart: stay in tray only. Overview / second launch: open settings.
            if suppress_first_window.replace(false) {
                info!("background launch — tray only (session restored from disk)");
                return;
            }
            open_settings(app, &shared);
        });
    }

    // Do not forward custom flags (e.g. --background) to GApplication — it only
    // accepts its own options and would abort with "Unknown option".
    let prog = std::env::args()
        .next()
        .unwrap_or_else(|| "nanuq".into());
    app.run_with_args(&[prog])
}

fn with_shared<F, R>(shared: &SharedRc, f: F) -> Option<R>
where
    F: FnOnce(&mut Shared) -> R,
{
    let mut guard = shared.borrow_mut();
    guard.as_mut().map(f)
}

fn persist_session(s: &mut Shared) {
    if let Err(e) = state::save_session(&s.session) {
        error!("save session: {e}");
    }
}

/// When a fast is running, keep login autostart enabled so the tray (and
/// completion alerts) come back after reboot without the user re-opening Nanuq.
fn ensure_autostart_for_active_fast(s: &mut Shared) {
    if s.session.is_active() && !s.config.autostart {
        s.config.autostart = true;
        if let Err(e) = s.config.save() {
            error!("save config for autostart: {e}");
        }
        info!("enabled Start on login so this fast resumes after reboot");
    }
    if s.config.autostart {
        if let Err(e) = s.config.apply_autostart() {
            error!("apply autostart: {e}");
        }
    }
}

fn poll_tray_commands(
    app: &libadwaita::Application,
    shared: &SharedRc,
    tray_rx: &Receiver<TrayCommand>,
) {
    loop {
        match tray_rx.try_recv() {
            Ok(cmd) => handle_command(app, shared, cmd),
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => break,
        }
    }
}

fn handle_command(app: &libadwaita::Application, shared: &SharedRc, cmd: TrayCommand) {
    match cmd {
        TrayCommand::StartCountUp => {
            start_free_at(shared, chrono::Utc::now());
        }
        TrayCommand::OpenStartFree => {
            let shared = Rc::clone(shared);
            settings_ui::show_free_fast_dialog(
                app,
                Rc::new(move |started_at| {
                    start_free_at(&shared, started_at);
                }),
            );
        }
        TrayCommand::StartCountdown(secs) => {
            start_timed_at(shared, secs, chrono::Utc::now());
        }
        TrayCommand::StartDefaultTimed => {
            let secs = with_shared(shared, |s| s.config.default_duration_secs).unwrap_or(16 * 3600);
            handle_command(app, shared, TrayCommand::StartCountdown(secs));
        }
        TrayCommand::OpenCustomTimed => {
            let shared = Rc::clone(shared);
            let default_dur =
                with_shared(&shared, |s| s.config.default_duration_secs).unwrap_or(16 * 3600);
            settings_ui::show_custom_duration_dialog(
                app,
                default_dur,
                Rc::new(move |timed| {
                    start_timed_at(&shared, timed.duration_secs, timed.started_at);
                }),
            );
        }
        TrayCommand::EditStartTime => {
            let Some((current, target)) = with_shared(shared, |s| {
                s.session
                    .started_at
                    .map(|t| (t, s.session.target_duration_secs))
            })
            .flatten() else {
                warn!("edit start time: no active session");
                return;
            };
            let shared = Rc::clone(shared);
            settings_ui::show_edit_start_dialog(
                app,
                current,
                target,
                Rc::new(move |started_at| {
                    apply_start_time(&shared, started_at);
                }),
            );
        }
        TrayCommand::Stop => {
            end_session(shared);
            info!("fast stopped — saved to disk");
        }
        TrayCommand::OpenSettings => open_settings(app, shared),
        TrayCommand::Quit => {
            with_shared(shared, |s| {
                let _ = state::save_session(&s.session);
                let _ = s.tray_tx.send(TrayUpdate::Shutdown);
            });
            app.quit();
        }
    }
}

fn start_free_at(shared: &SharedRc, started_at: chrono::DateTime<chrono::Utc>) {
    with_shared(shared, |s| {
        s.session.start_count_up_at(started_at);
        persist_session(s);
        ensure_autostart_for_active_fast(s);
    });
    push_tray(shared);
    info!(
        "started free fast at {} — saved to disk",
        started_at.to_rfc3339()
    );
}

fn start_timed_at(
    shared: &SharedRc,
    duration_secs: u64,
    started_at: chrono::DateTime<chrono::Utc>,
) {
    let mut celebrate = None;
    with_shared(shared, |s| {
        s.session.start_countdown_at(duration_secs, started_at);
        persist_session(s);
        ensure_autostart_for_active_fast(s);
        if s.session.needs_celebration() {
            let dur = s.session.target_duration_secs.unwrap_or(duration_secs);
            celebrate = Some((s.config.clone(), dur));
            history::record_session_best_effort(&s.session, Utc::now());
            s.session.mark_notified();
            persist_session(s);
        }
    });
    if let Some((cfg, dur)) = celebrate {
        notify::celebrate_completion(&cfg, dur);
    }
    push_tray(shared);
    info!(
        "started {duration_secs}s timed fast at {} — saved to disk",
        started_at.to_rfc3339()
    );
}

fn apply_start_time(shared: &SharedRc, started_at: chrono::DateTime<chrono::Utc>) {
    let mut celebrate = None;
    with_shared(shared, |s| {
        if !s.session.set_started_at(started_at) {
            warn!("could not set start time");
            return;
        }
        // If backdating pushes a timed fast past its target, celebrate once.
        if s.session.needs_celebration() {
            let dur = s
                .session
                .target_duration_secs
                .unwrap_or_else(|| s.session.elapsed_secs(Utc::now()));
            celebrate = Some((s.config.clone(), dur));
            history::record_session_best_effort(&s.session, Utc::now());
            s.session.mark_notified();
        }
        persist_session(s);
    });
    if let Some((cfg, dur)) = celebrate {
        notify::celebrate_completion(&cfg, dur);
    }
    push_tray(shared);
    info!(
        "updated start time to {} — saved to disk",
        started_at.to_rfc3339()
    );
}

/// Stop or clear the current session, logging it to history when eligible.
fn end_session(shared: &SharedRc) {
    with_shared(shared, |s| {
        if s.session.has_start_time() {
            history::record_session_best_effort(&s.session, Utc::now());
        }
        s.session.stop();
        persist_session(s);
    });
    push_tray(shared);
}

fn tick(shared: &SharedRc) {
    let mut celebrate = None;
    with_shared(shared, |s| {
        let now = Utc::now();
        if s.session.poll_completion(now) {
            info!("countdown reached zero");
            // Persist Completed phase immediately (before celebration side-effects).
            history::record_session_best_effort(&s.session, now);
            persist_session(s);
        }
        if s.session.needs_celebration() {
            let dur = s
                .session
                .target_duration_secs
                .unwrap_or_else(|| s.session.elapsed_secs(now));
            celebrate = Some((s.config.clone(), dur));
            // Ensure completed timed fasts are logged even if poll already ran.
            history::record_session_best_effort(&s.session, now);
            s.session.mark_notified();
            persist_session(s);
        }
    });
    if let Some((cfg, dur)) = celebrate {
        notify::celebrate_completion(&cfg, dur);
    }
    push_tray(shared);
}

fn push_tray(shared: &SharedRc) {
    with_shared(shared, |s| {
        let show_secs = s.config.tray_show_seconds;
        let title = s.session.tray_title(show_secs);
        let label = s.session.tray_label(show_secs);
        let label_guide = FastSession::tray_label_guide(show_secs).to_string();
        let _ = s.tray_tx.send(TrayUpdate::Refresh {
            title,
            label,
            label_guide,
            session: s.session.clone(),
            config: s.config.clone(),
        });
    });
}

fn open_settings(app: &libadwaita::Application, shared: &SharedRc) {
    for window in app.windows() {
        if window.title().as_deref() == Some("Nanuq Settings") {
            window.present();
            return;
        }
    }

    let Some(config) = with_shared(shared, |s| s.config.clone()) else {
        return;
    };

    let shared_cb = Rc::clone(shared);
    let session = settings_ui::SessionControls {
        get_session: {
            let shared = Rc::clone(shared);
            Rc::new(move || {
                with_shared(&shared, |s| s.session.clone()).unwrap_or_default()
            })
        },
        on_start_free: {
            let shared = Rc::clone(shared);
            Rc::new(move |started_at| {
                start_free_at(&shared, started_at);
            })
        },
        on_start_timed: {
            let shared = Rc::clone(shared);
            Rc::new(move |timed| {
                start_timed_at(&shared, timed.duration_secs, timed.started_at);
            })
        },
        on_edit_start: {
            let shared = Rc::clone(shared);
            Rc::new(move |started_at| {
                apply_start_time(&shared, started_at);
            })
        },
        on_stop: {
            let shared = Rc::clone(shared);
            Rc::new(move || {
                end_session(&shared);
            })
        },
    };

    settings_ui::show_settings(
        app,
        None::<&gtk4::Window>,
        config,
        session,
        Rc::new(move |new_cfg| {
            with_shared(&shared_cb, |s| {
                s.config = new_cfg;
            });
            push_tray(&shared_cb);
        }),
    );
}

#[allow(dead_code)]
fn _phase_name(p: SessionPhase) -> &'static str {
    match p {
        SessionPhase::Idle => "idle",
        SessionPhase::Active => "active",
        SessionPhase::Completed => "completed",
    }
}
