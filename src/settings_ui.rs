use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use chrono::{Datelike, Timelike};
use gtk4::cairo::Context as CairoContext;
use gtk4::gdk::RGBA;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Calendar, DrawingArea, Entry, EventControllerMotion, Label,
    Orientation, SpinButton, Switch,
};
use libadwaita::prelude::*;
use libadwaita::{
    ActionRow, AlertDialog, ApplicationWindow, HeaderBar, PreferencesGroup, PreferencesPage,
    PreferencesWindow, ResponseAppearance,
};

use crate::config::{format_duration_short, Config};
use crate::history::{self, ContribDay, FastHistory};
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
        .default_height(900)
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
            "Pick the date and time of your last meal, then start a free or timed fast. If a fast is already running, apply a new start time or stop it.",
        )
        .build();

    let status_row = ActionRow::builder()
        .title("Current session")
        .subtitle((session.get_session)().status_line())
        .build();
    session_group.add(&status_row);

    let initial_start = {
        let s = (session.get_session)();
        s.started_at
            .unwrap_or_else(chrono::Utc::now)
            .with_timezone(&chrono::Local)
    };
    let start_picker = DateTimePicker::new(initial_start);
    session_group.add(&start_picker.root);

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
        let start_picker = start_picker.clone();
        let preview_row = preview_row.clone();
        let status_row = status_row.clone();
        let get_session = Rc::clone(&session.get_session);
        let default_duration_secs = default_duration_secs.clone();
        let start_free_btn = start_free_btn.clone();
        let start_timed_btn = start_timed_btn.clone();
        let apply_start_btn = apply_start_btn.clone();
        let stop_btn = stop_btn.clone();
        move || {
            let start = start_picker.selected_utc();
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
                    local.format("%a %b %-d · %H:%M"),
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
                    local.format("%a %b %-d · %H:%M"),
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

    {
        let update = update_preview_and_buttons.clone();
        start_picker.connect_changed(move || update());
    }
    for spin in [&hours_spin, &mins_spin] {
        let update = update_preview_and_buttons.clone();
        spin.connect_value_changed(move |_| update());
    }

    {
        let start_picker = start_picker.clone();
        let on_start = Rc::clone(&session.on_start_free);
        let update = update_preview_and_buttons.clone();
        start_free_btn.connect_clicked(move |_| {
            on_start(start_picker.selected_utc());
            update();
        });
    }
    {
        let start_picker = start_picker.clone();
        let default_duration_secs = default_duration_secs.clone();
        let on_start = Rc::clone(&session.on_start_timed);
        let update = update_preview_and_buttons.clone();
        start_timed_btn.connect_clicked(move |_| {
            on_start(TimedStart {
                duration_secs: default_duration_secs(),
                started_at: start_picker.selected_utc(),
            });
            update();
        });
    }
    {
        let start_picker = start_picker.clone();
        let on_edit = Rc::clone(&session.on_edit_start);
        let update = update_preview_and_buttons.clone();
        apply_start_btn.connect_clicked(move |_| {
            on_edit(start_picker.selected_utc());
            update();
        });
    }
    {
        let on_stop = Rc::clone(&session.on_stop);
        let update = update_preview_and_buttons.clone();
        let start_picker = start_picker.clone();
        stop_btn.connect_clicked(move |_| {
            on_stop();
            start_picker.set_from_local(chrono::Local::now());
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
        .subtitle("Shows full precision next to the tray icon (updates every second)")
        .build();
    show_secs_row.add_suffix(&show_secs);
    show_secs_row.set_activatable_widget(Some(&show_secs));
    seconds_group.add(&show_secs_row);

    // Order: default duration, start from, presets, display
    timer_page.add(&duration_group);
    timer_page.add(&session_group);
    timer_page.add(&presets_group);
    timer_page.add(&seconds_group);

    // ── History page (contribution graph, stats, log) ───────────
    let history_page = build_history_page(&(session.get_session)());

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
    window.add(&history_page);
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

// ── History page ────────────────────────────────────────────────

const CONTRIB_WEEKS: u32 = 26;

fn build_history_page(current: &FastSession) -> PreferencesPage {
    let page = PreferencesPage::builder()
        .title("History")
        .icon_name("x-office-calendar-symbolic")
        .build();

    let hist = FastHistory::load().unwrap_or_else(|e| {
        tracing::warn!("history load failed: {e}");
        FastHistory::default()
    });
    // Include the in-progress fast in the activity graph only (not the log).
    let mut display_hist = hist.clone();
    if let Some(provisional) = provisional_entry(current) {
        let _ = display_hist.record_entry(provisional);
    }
    let hist = Rc::new(RefCell::new(hist));

    // —— Statistics ——
    let stats_group = PreferencesGroup::builder()
        .title("Statistics")
        .description("Totals from your logged free and timed fasts.")
        .build();
    let stats_rows: Rc<RefCell<Vec<ActionRow>>> = Rc::new(RefCell::new(Vec::new()));
    {
        let stats = hist.borrow().stats();
        for (title, value) in history::stats_rows(&stats) {
            let row = ActionRow::builder()
                .title(title)
                .subtitle(value)
                .build();
            stats_group.add(&row);
            stats_rows.borrow_mut().push(row);
        }
    }
    page.add(&stats_group);

    // —— Contribution graph ——
    let graph_group = PreferencesGroup::builder()
        .title("Activity")
        .description(
            "Each square is a day. Darker means more time fasting that day (last 26 weeks).",
        )
        .build();

    let cells = display_hist.contribution_grid(CONTRIB_WEEKS);
    let cells = Rc::new(cells);

    let month_bar = Label::builder()
        .halign(Align::Start)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    month_bar.set_markup(&month_bar_markup(&cells, CONTRIB_WEEKS));

    let drawing = DrawingArea::builder()
        .content_height(108)
        .hexpand(true)
        .vexpand(false)
        .halign(Align::Fill)
        .valign(Align::Center)
        .build();
    drawing.set_draw_func({
        let cells = Rc::clone(&cells);
        move |area, cr, width, height| {
            draw_contribution_graph(area, cr, width, height, &cells);
        }
    });

    // Hover tooltip with day details
    {
        let cells = Rc::clone(&cells);
        let drawing_tt = drawing.clone();
        let motion = EventControllerMotion::new();
        motion.connect_motion(move |_, x, y| {
            if let Some(day) = hit_test_contrib(&cells, drawing_tt.width(), drawing_tt.height(), x, y)
            {
                let text = if day.seconds == 0 {
                    format!("{} · no fast", day.date.format("%a %b %-d, %Y"))
                } else {
                    format!(
                        "{} · {}",
                        day.date.format("%a %b %-d, %Y"),
                        history::format_duration_long(day.seconds)
                    )
                };
                drawing_tt.set_tooltip_text(Some(&text));
            } else {
                drawing_tt.set_tooltip_text(None);
            }
        });
        drawing.add_controller(motion);
    }

    let legend = GtkBox::new(Orientation::Horizontal, 6);
    legend.set_halign(Align::End);
    legend.set_margin_top(6);
    let less = Label::builder()
        .label("Less")
        .css_classes(["dim-label", "caption"])
        .build();
    legend.append(&less);
    for level in 0..=4u8 {
        let swatch = DrawingArea::builder()
            .content_width(12)
            .content_height(12)
            .build();
        swatch.set_draw_func(move |_, cr, w, h| {
            let c = contrib_color(level);
            cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
            cr.rectangle(0.0, 0.0, w as f64, h as f64);
            let _ = cr.fill();
        });
        legend.append(&swatch);
    }
    let more = Label::builder()
        .label("More")
        .css_classes(["dim-label", "caption"])
        .build();
    legend.append(&more);

    let graph_box = GtkBox::new(Orientation::Vertical, 4);
    graph_box.set_margin_top(8);
    graph_box.set_margin_bottom(8);
    graph_box.set_margin_start(12);
    graph_box.set_margin_end(12);
    graph_box.append(&month_bar);
    graph_box.append(&drawing);
    graph_box.append(&legend);

    // PreferencesGroup only accepts ActionRow-like children via add; use a
    // single custom row via gtk Box embedded with set_header / extra child.
    // Adwaita PreferencesGroup::add accepts any Widget.
    graph_group.add(&graph_box);
    page.add(&graph_group);

    // —— Log ——
    let log_group = PreferencesGroup::builder()
        .title("Log")
        .description("Recent fasts, newest first. Fasts under one minute are not saved.")
        .build();

    let log_box = GtkBox::new(Orientation::Vertical, 0);
    rebuild_log_list(&log_box, &hist.borrow());
    log_group.add(&log_box);
    page.add(&log_group);

    // —— Manage ——
    let manage = PreferencesGroup::builder().title("Manage").build();
    let clear_btn = Button::builder()
        .label("Clear history…")
        .css_classes(["destructive-action"])
        .valign(Align::Center)
        .build();
    let clear_row = ActionRow::builder()
        .title("Delete all logged fasts")
        .subtitle("Statistics and the activity graph will reset")
        .build();
    clear_row.add_suffix(&clear_btn);
    manage.add(&clear_row);
    page.add(&manage);

    {
        let hist = Rc::clone(&hist);
        let stats_rows = Rc::clone(&stats_rows);
        let log_box = log_box.clone();
        let drawing = drawing.clone();
        let month_bar = month_bar.clone();
        let cells_cell = Rc::new(RefCell::new(Rc::clone(&cells)));

        clear_btn.connect_clicked(move |btn| {
            let parent = btn
                .root()
                .and_then(|r| r.downcast::<gtk4::Window>().ok());
            let dialog = AlertDialog::builder()
                .heading("Clear fasting history?")
                .body("This permanently deletes all logged fasts, statistics, and activity data.")
                .build();
            dialog.add_response("cancel", "Cancel");
            dialog.add_response("clear", "Clear history");
            dialog.set_response_appearance("clear", ResponseAppearance::Destructive);
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");

            let hist = Rc::clone(&hist);
            let stats_rows = Rc::clone(&stats_rows);
            let log_box = log_box.clone();
            let drawing = drawing.clone();
            let month_bar = month_bar.clone();
            let cells_cell = Rc::clone(&cells_cell);

            dialog.connect_response(None, move |_, response| {
                if response != "clear" {
                    return;
                }
                {
                    let mut h = hist.borrow_mut();
                    h.entries.clear();
                    if let Err(e) = h.save() {
                        tracing::error!("clear history: {e}");
                        return;
                    }
                }
                // Refresh stats subtitles
                let stats = hist.borrow().stats();
                let rows_data = history::stats_rows(&stats);
                for (row, (_, value)) in stats_rows.borrow().iter().zip(rows_data.iter()) {
                    row.set_subtitle(value);
                }
                // Refresh log
                while let Some(child) = log_box.first_child() {
                    log_box.remove(&child);
                }
                rebuild_log_list(&log_box, &hist.borrow());
                // Refresh graph
                let new_cells = Rc::new(hist.borrow().contribution_grid(CONTRIB_WEEKS));
                *cells_cell.borrow_mut() = Rc::clone(&new_cells);
                month_bar.set_markup(&month_bar_markup(&new_cells, CONTRIB_WEEKS));
                // Redraw with empty data by replacing draw_func
                let cells_draw = Rc::clone(&new_cells);
                drawing.set_draw_func(move |area, cr, width, height| {
                    draw_contribution_graph(area, cr, width, height, &cells_draw);
                });
                drawing.queue_draw();
            });

            if let Some(w) = parent.as_ref() {
                dialog.present(Some(w));
            } else {
                dialog.present(None::<&gtk4::Window>);
            }
        });
    }

    page
}

fn rebuild_log_list(log_box: &GtkBox, hist: &FastHistory) {
    let recent = hist.recent(40);
    if recent.is_empty() {
        let empty = ActionRow::builder()
            .title("No fasts logged yet")
            .subtitle("Finish a free or timed fast to see it here")
            .build();
        log_box.append(&empty);
        return;
    }
    for entry in recent {
        let row = ActionRow::builder()
            .title(entry.title_line())
            .subtitle(entry.subtitle_line())
            .build();
        log_box.append(&row);
    }
}

/// Build a temporary log entry for the live session so the graph stays current.
fn provisional_entry(session: &FastSession) -> Option<history::FastLogEntry> {
    if !session.is_active() {
        return None;
    }
    let started_at = session.started_at?;
    let now = chrono::Utc::now();
    let duration_secs = session.elapsed_secs(now);
    if duration_secs < 60 {
        return None;
    }
    Some(history::FastLogEntry {
        id: format!("provisional-{}", started_at.timestamp_millis()),
        started_at,
        ended_at: now,
        duration_secs,
        mode: session.mode,
        target_duration_secs: session.target_duration_secs,
        goal_met: false,
    })
}

fn month_bar_markup(cells: &[ContribDay], weeks: u32) -> String {
    let labels = history::month_labels(cells, weeks);
    if labels.is_empty() {
        return String::new();
    }
    // Simple spaced month names — visual alignment is approximate.
    let mut parts = Vec::new();
    let mut last_week = 0u32;
    for (week, name) in labels {
        let gap = week.saturating_sub(last_week);
        if gap > 0 && !parts.is_empty() {
            parts.push(" ".repeat((gap as usize).saturating_mul(2)));
        }
        parts.push(name);
        last_week = week + 1;
    }
    format!("<span size=\"small\">{}</span>", parts.join("  "))
}

fn contrib_color(level: u8) -> RGBA {
    // Cool polar-blue ramp that reads well on light and dark Adwaita.
    match level {
        0 => RGBA::new(0.5, 0.55, 0.6, 0.14),
        1 => RGBA::new(0.45, 0.72, 0.85, 0.45),
        2 => RGBA::new(0.30, 0.62, 0.82, 0.65),
        3 => RGBA::new(0.18, 0.48, 0.78, 0.85),
        _ => RGBA::new(0.10, 0.32, 0.65, 1.0),
    }
}

fn graph_layout(
    width: i32,
    height: i32,
    weeks: u32,
) -> (f64, f64, f64, f64) {
    // Returns (cell, gap, origin_x, origin_y)
    let label_w = 18.0_f64;
    let pad = 2.0_f64;
    let usable_w = (width as f64 - label_w - pad).max(1.0);
    let usable_h = (height as f64 - pad * 2.0).max(1.0);
    let gap = 2.0_f64;
    let cell_w = ((usable_w - gap * (weeks as f64 - 1.0)) / weeks as f64).max(2.0);
    let cell_h = ((usable_h - gap * 6.0) / 7.0).max(2.0);
    let cell = cell_w.min(cell_h);
    let total_h = cell * 7.0 + gap * 6.0;
    let origin_y = ((height as f64 - total_h) / 2.0).max(0.0);
    (cell, gap, label_w, origin_y)
}

fn draw_contribution_graph(
    _area: &DrawingArea,
    cr: &CairoContext,
    width: i32,
    height: i32,
    cells: &[ContribDay],
) {
    let weeks = CONTRIB_WEEKS;
    let (cell, gap, origin_x, origin_y) = graph_layout(width, height, weeks);

    // Weekday labels (S M …)
    cr.set_source_rgba(0.5, 0.5, 0.55, 0.7);
    cr.set_font_size(9.0);
    let day_labels = ["", "M", "", "W", "", "F", ""];
    for (row, lab) in day_labels.iter().enumerate() {
        if lab.is_empty() {
            continue;
        }
        let y = origin_y + row as f64 * (cell + gap) + cell * 0.75;
        cr.move_to(1.0, y);
        let _ = cr.show_text(lab);
    }

    for (i, day) in cells.iter().enumerate() {
        let week = (i / 7) as u32;
        let row = i % 7;
        if week >= weeks {
            break;
        }
        let x = origin_x + week as f64 * (cell + gap);
        let y = origin_y + row as f64 * (cell + gap);
        let c = contrib_color(day.level);
        cr.set_source_rgba(
            c.red() as f64,
            c.green() as f64,
            c.blue() as f64,
            c.alpha() as f64,
        );
        // Rounded-ish square via small radius approximation
        let r = (cell * 0.2).min(3.0);
        rounded_rect(cr, x, y, cell, cell, r);
        let _ = cr.fill();
    }
}

fn rounded_rect(cr: &CairoContext, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
    cr.arc(x + r, y + r, r, std::f64::consts::PI, 3.0 * std::f64::consts::FRAC_PI_2);
    cr.close_path();
}

fn hit_test_contrib(
    cells: &[ContribDay],
    width: i32,
    height: i32,
    x: f64,
    y: f64,
) -> Option<ContribDay> {
    let weeks = CONTRIB_WEEKS;
    let (cell, gap, origin_x, origin_y) = graph_layout(width, height, weeks);
    if x < origin_x || y < origin_y {
        return None;
    }
    let week = ((x - origin_x) / (cell + gap)).floor() as i32;
    let row = ((y - origin_y) / (cell + gap)).floor() as i32;
    if week < 0 || row < 0 || row > 6 || week as u32 >= weeks {
        return None;
    }
    // Check we're inside the cell, not the gap
    let lx = (x - origin_x) - week as f64 * (cell + gap);
    let ly = (y - origin_y) - row as f64 * (cell + gap);
    if lx > cell || ly > cell {
        return None;
    }
    let idx = week as usize * 7 + row as usize;
    cells.get(idx).copied()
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
        .default_width(440)
        .default_height(560)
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
        "Choose the date and time your fast actually started.",
    ));

    let picker = DateTimePicker::new(chrono::Local::now());
    content.append(&picker.root);

    let preview = Label::builder()
        .css_classes(["dim-label"])
        .wrap(true)
        .xalign(0.0)
        .build();
    content.append(&preview);

    let refresh = {
        let hours = hours.clone();
        let mins = mins.clone();
        let picker = picker.clone();
        let preview = preview.clone();
        move || {
            let dur = (hours.value() as u64 * 3600 + mins.value() as u64 * 60).max(60);
            let start = picker.selected_utc();
            let local = start.with_timezone(&chrono::Local);
            let elapsed = chrono::Utc::now()
                .signed_duration_since(start)
                .num_seconds()
                .max(0) as u64;
            let remaining = dur.saturating_sub(elapsed);
            let start_s = local.format("%a %b %-d · %H:%M").to_string();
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
    for spin in [&hours, &mins] {
        let refresh = refresh.clone();
        spin.connect_value_changed(move |_| refresh());
    }
    {
        let refresh = refresh.clone();
        picker.connect_changed(move || refresh());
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
        let picker = picker.clone();
        start_btn.connect_clicked(move |_| {
            let duration_secs = (hours.value() as u64 * 3600 + mins.value() as u64 * 60).max(60);
            on_start(TimedStart {
                duration_secs,
                started_at: picker.selected_utc(),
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
        .default_width(440)
        .default_height(480)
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
        "Pick the date and time your fast started. Use Now for right now.",
    ));

    let picker = DateTimePicker::new(chrono::Local::now());
    content.append(&picker.root);

    let preview = Label::builder()
        .css_classes(["dim-label"])
        .wrap(true)
        .xalign(0.0)
        .build();
    content.append(&preview);

    let refresh = {
        let picker = picker.clone();
        let preview = preview.clone();
        move || {
            let start = picker.selected_utc();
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
                    local.format("%a %b %-d · %H:%M"),
                    format_duration_short(elapsed)
                ));
            }
        }
    };
    refresh();
    {
        let refresh = refresh.clone();
        picker.connect_changed(move || refresh());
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
        let picker = picker.clone();
        start_btn.connect_clicked(move |_| {
            on_start(picker.selected_utc());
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
        .default_width(440)
        .default_height(500)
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
        "Current start: {}. Choose a new date and time below.",
        current_local.format("%a %Y-%m-%d %H:%M")
    )));

    let picker = DateTimePicker::new(current_local);
    content.append(&picker.root);

    let preview = Label::builder()
        .css_classes(["dim-label"])
        .wrap(true)
        .xalign(0.0)
        .build();
    content.append(&preview);

    let refresh = {
        let picker = picker.clone();
        let preview = preview.clone();
        let target = target_duration_secs;
        move || {
            let start = picker.selected_utc();
            let local = start.with_timezone(&chrono::Local);
            let elapsed = chrono::Utc::now()
                .signed_duration_since(start)
                .num_seconds()
                .max(0) as u64;
            let mut text = format!(
                "New start {} · elapsed {}",
                local.format("%a %b %-d · %H:%M"),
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
        picker.connect_changed(move || refresh());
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
        let picker = picker.clone();
        apply_btn.connect_clicked(move |_| {
            on_apply(picker.selected_utc());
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

/// Calendar + hour/minute time controls for choosing a fast start.
#[derive(Clone)]
struct DateTimePicker {
    root: GtkBox,
    calendar: Calendar,
    hour: SpinButton,
    minute: SpinButton,
}

impl DateTimePicker {
    fn new(initial: chrono::DateTime<chrono::Local>) -> Self {
        let calendar = Calendar::new();
        calendar.set_halign(Align::Center);
        calendar.set_show_heading(true);
        calendar.set_show_day_names(true);
        calendar.set_show_week_numbers(false);

        let hour = SpinButton::with_range(0.0, 23.0, 1.0);
        hour.set_wrap(true);
        hour.set_width_chars(2);
        hour.set_digits(0);
        hour.set_valign(Align::Center);
        hour.set_hexpand(false);

        let minute = SpinButton::with_range(0.0, 59.0, 1.0);
        minute.set_wrap(true);
        minute.set_width_chars(2);
        minute.set_digits(0);
        minute.set_valign(Align::Center);
        minute.set_hexpand(false);

        let time_row = GtkBox::new(Orientation::Horizontal, 8);
        time_row.set_halign(Align::Center);
        time_row.set_valign(Align::Center);
        time_row.append(
            &Label::builder()
                .label("Time")
                .css_classes(["dim-label"])
                .build(),
        );
        time_row.append(&hour);
        time_row.append(&Label::new(Some(":")));
        time_row.append(&minute);

        let now_btn = Button::builder()
            .label("Now")
            .css_classes(["flat", "pill"])
            .valign(Align::Center)
            .build();
        time_row.append(&now_btn);

        let root = GtkBox::new(Orientation::Vertical, 10);
        root.set_margin_top(8);
        root.set_margin_bottom(8);
        root.set_margin_start(8);
        root.set_margin_end(8);
        root.set_halign(Align::Fill);
        root.append(&calendar);
        root.append(&time_row);

        let picker = Self {
            root,
            calendar,
            hour,
            minute,
        };
        picker.set_from_local(initial);

        {
            let picker = picker.clone();
            now_btn.connect_clicked(move |_| {
                picker.set_from_local(chrono::Local::now());
            });
        }

        picker
    }

    fn set_from_local(&self, local: chrono::DateTime<chrono::Local>) {
        self.calendar.set_year(local.year());
        // GTK Calendar months are 0–11.
        self.calendar.set_month(local.month0() as i32);
        self.calendar.set_day(local.day() as i32);
        self.hour.set_value(local.hour() as f64);
        self.minute.set_value(local.minute() as f64);
    }

    fn selected_utc(&self) -> chrono::DateTime<chrono::Utc> {
        // Prefer year/month/day accessors — reliable across GTK versions.
        let year = self.calendar.year();
        let month = (self.calendar.month() + 1) as u32; // 0-based → 1-based
        let day = self.calendar.day() as u32;
        let hour = self.hour.value() as u32;
        let minute = self.minute.value() as u32;
        timer::start_time_from_local(year, month, day, hour, minute)
    }

    fn connect_changed<F>(&self, f: F)
    where
        F: Fn() + 'static + Clone,
    {
        {
            let f = f.clone();
            self.calendar.connect_day_selected(move |_| f());
        }
        {
            let f = f.clone();
            self.hour.connect_value_changed(move |_| f());
        }
        {
            let f = f;
            self.minute.connect_value_changed(move |_| f());
        }
    }
}
