use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Entry, Label, Orientation, SpinButton, Switch,
};
use libadwaita::prelude::*;
use libadwaita::{
    ActionRow, ApplicationWindow, HeaderBar, PreferencesGroup, PreferencesPage, PreferencesWindow,
};

use crate::config::{format_duration_short, Config};
use crate::notify;
use crate::timer::{self, FastSession};

pub type ConfigChangedCb = Rc<dyn Fn(Config)>;

/// Live session controls for the Timer settings page.
pub struct SessionControls {
    pub get_session: Rc<dyn Fn() -> FastSession>,
    pub on_start_free: Rc<dyn Fn(chrono::DateTime<chrono::Utc>)>,
    pub on_start_timed: Rc<dyn Fn(TimedStart)>,
    pub on_edit_start: Rc<dyn Fn(chrono::DateTime<chrono::Utc>)>,
    pub on_stop: Rc<dyn Fn()>,
}

/// Result of starting a timed fast with an optional backdated start.
pub struct TimedStart {
    pub duration_secs: u64,
    pub started_at: chrono::DateTime<chrono::Utc>,
}

pub fn show_settings(
    app: &libadwaita::Application,
    parent: Option<&impl IsA<gtk4::Window>>,
    config: Config,
    session: SessionControls,
    on_changed: ConfigChangedCb,
) {
    let window = PreferencesWindow::builder()
        .application(app)
        .title("Nanuq Settings")
        .search_enabled(false)
        .default_width(540)
        .default_height(760)
        .build();

    if let Some(p) = parent {
        window.set_transient_for(Some(p));
    }

    let cfg = Rc::new(RefCell::new(config));

    // ── Timer page ──────────────────────────────────────────────
    let timer_page = PreferencesPage::builder()
        .title("Timer")
        .icon_name("org.gnome.Settings-time-symbolic")
        .build();

    // Default duration (defined first so Start from can use it)
    let duration_group = PreferencesGroup::builder()
        .title("Default timed fast")
        .description("Used by “Start timed fast” below and quick starts in the tray.")
        .build();

    let hours_spin = SpinButton::with_range(0.0, 168.0, 1.0);
    let mins_spin = SpinButton::with_range(0.0, 59.0, 1.0);
    {
        let c = cfg.borrow();
        hours_spin.set_value((c.default_duration_secs / 3600) as f64);
        mins_spin.set_value(((c.default_duration_secs % 3600) / 60) as f64);
    }
    hours_spin.set_valign(Align::Center);
    mins_spin.set_valign(Align::Center);
    // Keep spinbuttons compact — never expand to fill the row height.
    hours_spin.set_hexpand(false);
    mins_spin.set_hexpand(false);
    hours_spin.set_vexpand(false);
    mins_spin.set_vexpand(false);

    let hours_row = ActionRow::builder()
        .title("Hours")
        .subtitle("Default timed-fast length")
        .build();
    hours_row.add_suffix(&hours_spin);
    duration_group.add(&hours_row);

    let mins_row = ActionRow::builder()
        .title("Minutes")
        .build();
    mins_row.add_suffix(&mins_spin);
    duration_group.add(&mins_row);

    // —— Start from (last meal / backdate) ——
    // One control per ActionRow — stuffing button bars into a suffix breaks Adwaita layout.
    let session_group = PreferencesGroup::builder()
        .title("Start from")
        .description(
            "Set when you last ate, then start a free or timed fast. If a fast is already running, apply a new start time or stop it.",
        )
        .build();

    let status_row = ActionRow::builder()
        .title("Current session")
        .subtitle((session.get_session)().status_line())
        .build();
    session_group.add(&status_row);

    let ago_h = SpinButton::with_range(0.0, 30.0 * 24.0, 1.0);
    let ago_m = SpinButton::with_range(0.0, 59.0, 1.0);
    {
        let s = (session.get_session)();
        if let Some(start) = s.started_at {
            let elapsed = chrono::Utc::now()
                .signed_duration_since(start)
                .num_seconds()
                .max(0) as u64;
            ago_h.set_value((elapsed / 3600) as f64);
            ago_m.set_value(((elapsed % 3600) / 60) as f64);
        } else {
            ago_h.set_value(0.0);
            ago_m.set_value(0.0);
        }
    }
    ago_h.set_valign(Align::Center);
    ago_m.set_valign(Align::Center);
    ago_h.set_hexpand(false);
    ago_m.set_hexpand(false);
    ago_h.set_vexpand(false);
    ago_m.set_vexpand(false);

    let ago_h_row = ActionRow::builder()
        .title("Hours ago")
        .subtitle("When you last ate (0 = now)")
        .build();
    ago_h_row.add_suffix(&ago_h);
    session_group.add(&ago_h_row);

    let ago_m_row = ActionRow::builder()
        .title("Minutes ago")
        .build();
    ago_m_row.add_suffix(&ago_m);
    session_group.add(&ago_m_row);

    let preview_row = ActionRow::builder()
        .title("Preview")
        .subtitle("—")
        .build();
    session_group.add(&preview_row);

    let default_duration_secs = {
        let hours_spin = hours_spin.clone();
        let mins_spin = mins_spin.clone();
        move || (hours_spin.value() as u64 * 3600 + mins_spin.value() as u64 * 60).max(60)
    };

    // Compact pill buttons on separate rows (standard Adwaita pattern).
    let start_free_btn = Button::builder()
        .label("Start")
        .css_classes(["suggested-action", "pill"])
        .valign(Align::Center)
        .build();
    let start_timed_btn = Button::builder()
        .label("Start")
        .css_classes(["pill"])
        .valign(Align::Center)
        .build();
    let apply_start_btn = Button::builder()
        .label("Apply")
        .css_classes(["pill"])
        .valign(Align::Center)
        .build();
    let stop_btn = Button::builder()
        .label("Stop")
        .css_classes(["destructive-action", "pill"])
        .valign(Align::Center)
        .build();

    let free_row = ActionRow::builder()
        .title("Start free fast")
        .subtitle("Count-up from the last-ate time above")
        .build();
    free_row.add_suffix(&start_free_btn);
    session_group.add(&free_row);

    let timed_row = ActionRow::builder()
        .title("Start timed fast")
        .subtitle("Uses default duration above")
        .build();
    timed_row.add_suffix(&start_timed_btn);
    session_group.add(&timed_row);

    let apply_row = ActionRow::builder()
        .title("Apply start time")
        .subtitle("Update the running fast’s start")
        .build();
    apply_row.add_suffix(&apply_start_btn);
    session_group.add(&apply_row);

    let stop_row = ActionRow::builder()
        .title("Stop fast")
        .subtitle("End or clear the current session")
        .build();
    stop_row.add_suffix(&stop_btn);
    session_group.add(&stop_row);

    {
        let s = (session.get_session)();
        let active = s.has_start_time();
        start_free_btn.set_sensitive(!active);
        start_timed_btn.set_sensitive(!active);
        apply_start_btn.set_sensitive(active);
        stop_btn.set_sensitive(active);
    }

    let update_preview_and_buttons = {
        let ago_h = ago_h.clone();
        let ago_m = ago_m.clone();
        let preview_row = preview_row.clone();
        let status_row = status_row.clone();
        let get_session = Rc::clone(&session.get_session);
        let default_duration_secs = default_duration_secs.clone();
        let start_free_btn = start_free_btn.clone();
        let start_timed_btn = start_timed_btn.clone();
        let apply_start_btn = apply_start_btn.clone();
        let stop_btn = stop_btn.clone();
        move || {
            let start = timer::start_time_from_ago(ago_h.value() as u64, ago_m.value() as u64);
            let local = start.with_timezone(&chrono::Local);
            let elapsed = chrono::Utc::now()
                .signed_duration_since(start)
                .num_seconds()
                .max(0) as u64;
            let sess = get_session();
            status_row.set_subtitle(&sess.status_line());

            let dur = default_duration_secs();
            let line = if sess.has_start_time() {
                let mut t = format!(
                    "Would set start to {} · elapsed {}",
                    local.format("%a %H:%M"),
                    format_duration_short(elapsed)
                );
                if let Some(target) = sess.target_duration_secs {
                    if elapsed >= target {
                        t.push_str(" · target already reached");
                    } else {
                        t.push_str(&format!(
                            " · {} left",
                            format_duration_short(target.saturating_sub(elapsed))
                        ));
                    }
                }
                t
            } else if elapsed == 0 {
                format!(
                    "Starts now · free from 0, or timed {}",
                    format_duration_short(dur)
                )
            } else {
                format!(
                    "Starts {} · already {} in · {} left if timed {}",
                    local.format("%a %H:%M"),
                    format_duration_short(elapsed),
                    format_duration_short(dur.saturating_sub(elapsed)),
                    format_duration_short(dur)
                )
            };
            preview_row.set_subtitle(&line);

            let active = sess.has_start_time();
            start_free_btn.set_sensitive(!active);
            start_timed_btn.set_sensitive(!active);
            apply_start_btn.set_sensitive(active);
            stop_btn.set_sensitive(active);
        }
    };
    update_preview_and_buttons();

    for spin in [&ago_h, &ago_m, &hours_spin, &mins_spin] {
        let update = update_preview_and_buttons.clone();
        spin.connect_value_changed(move |_| update());
    }

    {
        let ago_h = ago_h.clone();
        let ago_m = ago_m.clone();
        let on_start = Rc::clone(&session.on_start_free);
        let update = update_preview_and_buttons.clone();
        start_free_btn.connect_clicked(move |_| {
            let started_at =
                timer::start_time_from_ago(ago_h.value() as u64, ago_m.value() as u64);
            on_start(started_at);
            update();
        });
    }
    {
        let ago_h = ago_h.clone();
        let ago_m = ago_m.clone();
        let default_duration_secs = default_duration_secs.clone();
        let on_start = Rc::clone(&session.on_start_timed);
        let update = update_preview_and_buttons.clone();
        start_timed_btn.connect_clicked(move |_| {
            let started_at =
                timer::start_time_from_ago(ago_h.value() as u64, ago_m.value() as u64);
            on_start(TimedStart {
                duration_secs: default_duration_secs(),
                started_at,
            });
            update();
        });
    }
    {
        let ago_h = ago_h.clone();
        let ago_m = ago_m.clone();
        let on_edit = Rc::clone(&session.on_edit_start);
        let update = update_preview_and_buttons.clone();
        apply_start_btn.connect_clicked(move |_| {
            let started_at =
                timer::start_time_from_ago(ago_h.value() as u64, ago_m.value() as u64);
            on_edit(started_at);
            update();
        });
    }
    {
        let on_stop = Rc::clone(&session.on_stop);
        let update = update_preview_and_buttons.clone();
        let ago_h = ago_h.clone();
        let ago_m = ago_m.clone();
        stop_btn.connect_clicked(move |_| {
            on_stop();
            ago_h.set_value(0.0);
            ago_m.set_value(0.0);
            update();
        });
    }

    {
        let update = update_preview_and_buttons.clone();
        let window_weak = window.downgrade();
        glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
            if window_weak.upgrade().is_some() {
                update();
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    let presets_group = PreferencesGroup::builder()
        .title("Tray presets")
        .description(
            "Comma-separated hours (e.g. 12, 16, 18, 20, 24). Shown as quick starts in the tray menu.",
        )
        .build();

    let presets_entry = Entry::builder()
        .placeholder_text("12, 16, 18, 20, 24")
        .hexpand(true)
        .build();
    {
        let hours: Vec<String> = cfg
            .borrow()
            .presets_secs
            .iter()
            .map(|s| {
                if s % 3600 == 0 {
                    format!("{}", s / 3600)
                } else {
                    format!("{:.1}", *s as f64 / 3600.0)
                }
            })
            .collect();
        presets_entry.set_text(&hours.join(", "));
    }
    let presets_row = ActionRow::builder().title("Preset hours").build();
    presets_row.add_suffix(&presets_entry);
    presets_group.add(&presets_row);

    let seconds_group = PreferencesGroup::builder().title("Display").build();
    let show_secs = Switch::builder()
        .valign(Align::Center)
        .active(cfg.borrow().tray_show_seconds)
        .build();
    let show_secs_row = ActionRow::builder()
        .title("Show seconds in tray")
        .subtitle("Updates the tray title every second with full precision")
        .build();
    show_secs_row.add_suffix(&show_secs);
    show_secs_row.set_activatable_widget(Some(&show_secs));
    seconds_group.add(&show_secs_row);

    // Order: default duration, start from, presets, display
    timer_page.add(&duration_group);
    timer_page.add(&session_group);
    timer_page.add(&presets_group);
    timer_page.add(&seconds_group);

    // ── Alerts page ─────────────────────────────────────────────
    let alerts_page = PreferencesPage::builder()
        .title("Alerts")
        .icon_name("org.gnome.Settings-notifications-symbolic")
        .build();

    let notif_group = PreferencesGroup::builder().title("Notifications").build();
    let notif_switch = Switch::builder()
        .valign(Align::Center)
        .active(cfg.borrow().notifications_enabled)
        .build();
    let notif_row = ActionRow::builder()
        .title("Desktop notification on complete")
        .build();
    notif_row.add_suffix(&notif_switch);
    notif_row.set_activatable_widget(Some(&notif_switch));
    notif_group.add(&notif_row);

    let sound_group = PreferencesGroup::builder()
        .title("Celebration sound")
        .description("Loud ta-da when a timed fast finishes.")
        .build();

    let sound_switch = Switch::builder()
        .valign(Align::Center)
        .active(cfg.borrow().sound_enabled)
        .build();
    let sound_row = ActionRow::builder()
        .title("Play sound on complete")
        .build();
    sound_row.add_suffix(&sound_switch);
    sound_row.set_activatable_widget(Some(&sound_switch));
    sound_group.add(&sound_row);

    let volume_spin = SpinButton::with_range(0.0, 100.0, 5.0);
    volume_spin.set_value((cfg.borrow().sound_volume * 100.0) as f64);
    volume_spin.set_valign(Align::Center);
    let volume_row = ActionRow::builder()
        .title("Volume")
        .subtitle("0 – 100%")
        .build();
    volume_row.add_suffix(&volume_spin);
    sound_group.add(&volume_row);

    let sound_path_entry = Entry::builder()
        .placeholder_text("Leave empty for built-in ta-da")
        .hexpand(true)
        .build();
    if let Some(p) = &cfg.borrow().sound_path {
        sound_path_entry.set_text(&p.display().to_string());
    }
    let path_row = ActionRow::builder()
        .title("Custom sound file")
        .subtitle("Optional path to .wav / .ogg / .mp3")
        .build();
    path_row.add_suffix(&sound_path_entry);
    sound_group.add(&path_row);

    let test_btn = Button::builder()
        .label("Test sound")
        .css_classes(["suggested-action"])
        .build();
    let test_row = ActionRow::builder().title("Preview").build();
    test_row.add_suffix(&test_btn);
    sound_group.add(&test_row);

    alerts_page.add(&notif_group);
    alerts_page.add(&sound_group);

    // ── Startup page ────────────────────────────────────────────
    let startup_page = PreferencesPage::builder()
        .title("Startup")
        .icon_name("system-run-symbolic")
        .build();

    let auto_group = PreferencesGroup::builder()
        .title("Login")
        .description(
            "Timers are always saved to disk (wall-clock). Turning this on also relaunches Nanuq in the tray after reboot so countdowns can still notify you.",
        )
        .build();
    let auto_switch = Switch::builder()
        .valign(Align::Center)
        .active(cfg.borrow().autostart)
        .build();
    let auto_row = ActionRow::builder()
        .title("Start Nanuq on login")
        .subtitle("Recommended while fasting — resumes the tray after reboot")
        .build();
    auto_row.add_suffix(&auto_switch);
    auto_row.set_activatable_widget(Some(&auto_switch));
    auto_group.add(&auto_row);
    startup_page.add(&auto_group);

    // ── About ───────────────────────────────────────────────────
    let about_page = PreferencesPage::builder()
        .title("About")
        .icon_name("dialog-information-symbolic")
        .build();
    let about_group = PreferencesGroup::builder()
        .title("Nanuq")
        .description(
            "Inuktitut for polar bear — endure and renew. A fasting tracker for GNOME and Zorin OS.",
        )
        .build();
    let version_row = ActionRow::builder()
        .title("Version")
        .subtitle(env!("CARGO_PKG_VERSION"))
        .build();
    about_group.add(&version_row);
    about_page.add(&about_group);

    window.add(&timer_page);
    window.add(&alerts_page);
    window.add(&startup_page);
    window.add(&about_page);

    // ── Collect & save ──────────────────────────────────────────
    let collect = {
        let cfg = Rc::clone(&cfg);
        let hours_spin = hours_spin.clone();
        let mins_spin = mins_spin.clone();
        let presets_entry = presets_entry.clone();
        let show_secs = show_secs.clone();
        let notif_switch = notif_switch.clone();
        let sound_switch = sound_switch.clone();
        let volume_spin = volume_spin.clone();
        let sound_path_entry = sound_path_entry.clone();
        let auto_switch = auto_switch.clone();
        move || {
            let hours = hours_spin.value() as u64;
            let mins = mins_spin.value() as u64;
            let mut default_duration_secs = hours * 3600 + mins * 60;
            if default_duration_secs == 0 {
                default_duration_secs = 60;
            }

            let presets_secs: Vec<u64> = presets_entry
                .text()
                .split([',', ' '])
                .filter_map(|part| {
                    let part = part.trim();
                    if part.is_empty() {
                        return None;
                    }
                    part.parse::<f64>().ok().map(|h| (h * 3600.0).round() as u64)
                })
                .filter(|&s| s > 0)
                .collect();

            let sound_path = {
                let t = sound_path_entry.text();
                let t = t.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(t))
                }
            };

            let mut c = cfg.borrow().clone();
            c.default_duration_secs = default_duration_secs;
            if !presets_secs.is_empty() {
                c.presets_secs = presets_secs;
            }
            c.tray_show_seconds = show_secs.is_active();
            c.notifications_enabled = notif_switch.is_active();
            c.sound_enabled = sound_switch.is_active();
            c.sound_volume = (volume_spin.value() as f32 / 100.0).clamp(0.0, 1.0);
            c.sound_path = sound_path;
            c.autostart = auto_switch.is_active();
            c
        }
    };

    {
        let collect = collect.clone();
        test_btn.connect_clicked(move |_| {
            let c = collect();
            notify::test_sound(&c);
        });
    }

    {
        let collect = collect.clone();
        let on_changed = Rc::clone(&on_changed);
        window.connect_close_request(move |_| {
            let c = collect();
            if let Err(e) = c.save() {
                tracing::error!("save config: {e}");
            }
            if let Err(e) = c.apply_autostart() {
                tracing::error!("autostart: {e}");
            }
            on_changed(c);
            glib::Propagation::Proceed
        });
    }

    for switch in [&show_secs, &notif_switch, &sound_switch, &auto_switch] {
        let collect = collect.clone();
        let on_changed = Rc::clone(&on_changed);
        switch.connect_active_notify(move |_| {
            let c = collect();
            let _ = c.save();
            if let Err(e) = c.apply_autostart() {
                tracing::error!("autostart: {e}");
            }
            on_changed(c);
        });
    }

    window.present();
}

/// Custom timed fast: duration + when the fast actually started.
pub fn show_custom_duration_dialog(
    app: &libadwaita::Application,
    default_duration_secs: u64,
    on_start: Rc<dyn Fn(TimedStart)>,
) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Custom timed fast")
        .default_width(420)
        .default_height(360)
        .resizable(false)
        .build();

    let header = HeaderBar::new();
    let content = GtkBox::new(Orientation::Vertical, 14);
    content.set_margin_top(16);
    content.set_margin_bottom(20);
    content.set_margin_start(24);
    content.set_margin_end(24);

    content.append(&section_label("Fast duration"));

    let def_h = (default_duration_secs / 3600) as f64;
    let def_m = ((default_duration_secs % 3600) / 60) as f64;
    let hours = SpinButton::with_range(0.0, 168.0, 1.0);
    hours.set_value(if def_h > 0.0 || def_m > 0.0 {
        def_h
    } else {
        16.0
    });
    let mins = SpinButton::with_range(0.0, 59.0, 1.0);
    mins.set_value(def_m);

    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_halign(Align::Start);
    row.append(&hours);
    row.append(&Label::new(Some("hours")));
    row.append(&mins);
    row.append(&Label::new(Some("minutes")));
    content.append(&row);

    content.append(&section_label("When did you last eat?"));
    content.append(&dim_label(
        "Backdate the start if your fast already began (e.g. dinner an hour ago).",
    ));

    let (ago_h, ago_m, ago_row) = ago_spinners(0, 0);
    content.append(&ago_row);

    let preview = Label::builder()
        .css_classes(["dim-label"])
        .wrap(true)
        .xalign(0.0)
        .build();
    content.append(&preview);

    let refresh = {
        let hours = hours.clone();
        let mins = mins.clone();
        let ago_h = ago_h.clone();
        let ago_m = ago_m.clone();
        let preview = preview.clone();
        move || {
            let dur = (hours.value() as u64 * 3600 + mins.value() as u64 * 60).max(60);
            let start = timer::start_time_from_ago(ago_h.value() as u64, ago_m.value() as u64);
            let local = start.with_timezone(&chrono::Local);
            let elapsed = chrono::Utc::now()
                .signed_duration_since(start)
                .num_seconds()
                .max(0) as u64;
            let remaining = dur.saturating_sub(elapsed);
            let start_s = local.format("%a %H:%M").to_string();
            if elapsed >= dur {
                preview.set_text(&format!(
                    "Starts {start_s} · already past {} — will complete immediately",
                    format_duration_short(dur)
                ));
            } else if elapsed == 0 {
                preview.set_text(&format!(
                    "Starts now · {} countdown",
                    format_duration_short(dur)
                ));
            } else {
                preview.set_text(&format!(
                    "Starts {start_s} · already {} in · {} left",
                    format_duration_short(elapsed),
                    format_duration_short(remaining)
                ));
            }
        }
    };
    refresh();
    for spin in [&hours, &mins, &ago_h, &ago_m] {
        let refresh = refresh.clone();
        spin.connect_value_changed(move |_| refresh());
    }

    let start_btn = Button::builder()
        .label("Start timed fast")
        .css_classes(["suggested-action", "pill"])
        .halign(Align::Center)
        .build();
    content.append(&start_btn);

    let outer = GtkBox::new(Orientation::Vertical, 0);
    outer.append(&header);
    outer.append(&content);
    window.set_content(Some(&outer));

    {
        let window = window.clone();
        start_btn.connect_clicked(move |_| {
            let duration_secs = (hours.value() as u64 * 3600 + mins.value() as u64 * 60).max(60);
            let started_at =
                timer::start_time_from_ago(ago_h.value() as u64, ago_m.value() as u64);
            on_start(TimedStart {
                duration_secs,
                started_at,
            });
            window.close();
        });
    }

    window.present();
}

pub fn show_free_fast_dialog(
    app: &libadwaita::Application,
    on_start: Rc<dyn Fn(chrono::DateTime<chrono::Utc>)>,
) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Start free fast")
        .default_width(400)
        .default_height(280)
        .resizable(false)
        .build();

    let header = HeaderBar::new();
    let content = GtkBox::new(Orientation::Vertical, 14);
    content.set_margin_top(16);
    content.set_margin_bottom(20);
    content.set_margin_start(24);
    content.set_margin_end(24);

    content.append(&section_label("When did you last eat?"));
    content.append(&dim_label(
        "Leave at 0h 0m to start from now. Set 1h if dinner was an hour ago.",
    ));

    let (ago_h, ago_m, ago_row) = ago_spinners(0, 0);
    content.append(&ago_row);

    let preview = Label::builder()
        .css_classes(["dim-label"])
        .wrap(true)
        .xalign(0.0)
        .build();
    content.append(&preview);

    let refresh = {
        let ago_h = ago_h.clone();
        let ago_m = ago_m.clone();
        let preview = preview.clone();
        move || {
            let start = timer::start_time_from_ago(ago_h.value() as u64, ago_m.value() as u64);
            let local = start.with_timezone(&chrono::Local);
            let elapsed = chrono::Utc::now()
                .signed_duration_since(start)
                .num_seconds()
                .max(0) as u64;
            if elapsed == 0 {
                preview.set_text("Starts now · elapsed 0m");
            } else {
                preview.set_text(&format!(
                    "Starts {} · already elapsed {}",
                    local.format("%a %H:%M"),
                    format_duration_short(elapsed)
                ));
            }
        }
    };
    refresh();
    {
        let refresh = refresh.clone();
        ago_h.connect_value_changed(move |_| refresh());
    }
    {
        let refresh = refresh.clone();
        ago_m.connect_value_changed(move |_| refresh());
    }

    let start_btn = Button::builder()
        .label("Start free fast")
        .css_classes(["suggested-action", "pill"])
        .halign(Align::Center)
        .build();
    content.append(&start_btn);

    let outer = GtkBox::new(Orientation::Vertical, 0);
    outer.append(&header);
    outer.append(&content);
    window.set_content(Some(&outer));

    {
        let window = window.clone();
        start_btn.connect_clicked(move |_| {
            let started_at =
                timer::start_time_from_ago(ago_h.value() as u64, ago_m.value() as u64);
            on_start(started_at);
            window.close();
        });
    }

    window.present();
}

pub fn show_edit_start_dialog(
    app: &libadwaita::Application,
    current_start: chrono::DateTime<chrono::Utc>,
    target_duration_secs: Option<u64>,
    on_apply: Rc<dyn Fn(chrono::DateTime<chrono::Utc>)>,
) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Edit start time")
        .default_width(420)
        .default_height(300)
        .resizable(false)
        .build();

    let header = HeaderBar::new();
    let content = GtkBox::new(Orientation::Vertical, 14);
    content.set_margin_top(16);
    content.set_margin_bottom(20);
    content.set_margin_start(24);
    content.set_margin_end(24);

    let current_local = current_start.with_timezone(&chrono::Local);
    content.append(&section_label("When did this fast start?"));
    content.append(&dim_label(&format!(
        "Current start: {} · set how long ago your last meal ended.",
        current_local.format("%a %Y-%m-%d %H:%M")
    )));

    let elapsed_now = chrono::Utc::now()
        .signed_duration_since(current_start)
        .num_seconds()
        .max(0) as u64;
    let (ago_h, ago_m, ago_row) = ago_spinners(elapsed_now / 3600, (elapsed_now % 3600) / 60);
    content.append(&ago_row);

    let preview = Label::builder()
        .css_classes(["dim-label"])
        .wrap(true)
        .xalign(0.0)
        .build();
    content.append(&preview);

    let refresh = {
        let ago_h = ago_h.clone();
        let ago_m = ago_m.clone();
        let preview = preview.clone();
        let target = target_duration_secs;
        move || {
            let start = timer::start_time_from_ago(ago_h.value() as u64, ago_m.value() as u64);
            let local = start.with_timezone(&chrono::Local);
            let elapsed = chrono::Utc::now()
                .signed_duration_since(start)
                .num_seconds()
                .max(0) as u64;
            let mut text = format!(
                "New start {} · elapsed {}",
                local.format("%a %H:%M"),
                format_duration_short(elapsed)
            );
            if let Some(dur) = target {
                let rem = dur.saturating_sub(elapsed);
                if elapsed >= dur {
                    text.push_str(" · target already reached");
                } else {
                    text.push_str(&format!(" · {} left", format_duration_short(rem)));
                }
            }
            preview.set_text(&text);
        }
    };
    refresh();
    {
        let refresh = refresh.clone();
        ago_h.connect_value_changed(move |_| refresh());
    }
    {
        let refresh = refresh.clone();
        ago_m.connect_value_changed(move |_| refresh());
    }

    let apply_btn = Button::builder()
        .label("Save start time")
        .css_classes(["suggested-action", "pill"])
        .halign(Align::Center)
        .build();
    content.append(&apply_btn);

    let outer = GtkBox::new(Orientation::Vertical, 0);
    outer.append(&header);
    outer.append(&content);
    window.set_content(Some(&outer));

    {
        let window = window.clone();
        apply_btn.connect_clicked(move |_| {
            let started_at =
                timer::start_time_from_ago(ago_h.value() as u64, ago_m.value() as u64);
            on_apply(started_at);
            window.close();
        });
    }

    window.present();
}

fn section_label(text: &str) -> Label {
    Label::builder()
        .label(text)
        .css_classes(["heading"])
        .xalign(0.0)
        .build()
}

fn dim_label(text: &str) -> Label {
    Label::builder()
        .label(text)
        .css_classes(["dim-label"])
        .wrap(true)
        .xalign(0.0)
        .build()
}

fn ago_spinners(hours: u64, minutes: u64) -> (SpinButton, SpinButton, GtkBox) {
    let ago_h = SpinButton::with_range(0.0, 30.0 * 24.0, 1.0);
    ago_h.set_value(hours as f64);
    let ago_m = SpinButton::with_range(0.0, 59.0, 1.0);
    ago_m.set_value(minutes as f64);
    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_halign(Align::Start);
    row.append(&ago_h);
    row.append(&Label::new(Some("hours ago")));
    row.append(&ago_m);
    row.append(&Label::new(Some("minutes ago")));
    (ago_h, ago_m, row)
}
