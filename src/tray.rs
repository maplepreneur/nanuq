use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use image::GenericImageView;
use ksni::blocking::TrayMethods;
use ksni::menu::StandardItem;
use tracing::{error, info};

use crate::config::{format_duration_short, Config};
use crate::timer::{FastSession, SessionPhase};

/// Polar bear emoji 🐻‍❄️ on a transparent background (no white square).
fn tray_icon_pixmaps() -> &'static [ksni::Icon] {
    static ICONS: OnceLock<Vec<ksni::Icon>> = OnceLock::new();
    ICONS.get_or_init(|| {
        const EMBEDDED: &[&[u8]] = &[
            include_bytes!("../assets/icons/tray/polar-bear-emoji-22.png"),
            include_bytes!("../assets/icons/tray/polar-bear-emoji-32.png"),
            include_bytes!("../assets/icons/tray/polar-bear-emoji-48.png"),
            include_bytes!("../assets/icons/tray/polar-bear-emoji-64.png"),
            include_bytes!("../assets/icons/tray/polar-bear-emoji-128.png"),
        ];
        EMBEDDED
            .iter()
            .filter_map(|bytes| {
                let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
                    .ok()?;
                let (width, height) = img.dimensions();
                let mut data = img.into_rgba8().into_vec();
                // SNI expects ARGB32 (network byte order per pixel).
                for pixel in data.chunks_exact_mut(4) {
                    pixel.rotate_right(1); // RGBA → ARGB
                }
                Some(ksni::Icon {
                    width: width as i32,
                    height: height as i32,
                    data,
                })
            })
            .collect()
    })
}

/// Commands from the tray menu → application (GTK main thread).
#[derive(Debug, Clone)]
pub enum TrayCommand {
    /// Immediate free fast starting now.
    StartCountUp,
    /// Free fast with a custom start time dialog.
    OpenStartFree,
    StartCountdown(u64),
    StartDefaultTimed,
    OpenCustomTimed,
    /// Edit start time of the active/completed session.
    EditStartTime,
    Stop,
    OpenSettings,
    Quit,
}

/// Updates from the application → tray thread.
#[derive(Debug, Clone)]
pub enum TrayUpdate {
    Refresh {
        title: String,
        label: String,
        label_guide: String,
        session: FastSession,
        config: Config,
    },
    Shutdown,
}

struct NanuqTray {
    title: String,
    /// Panel text next to the icon (Ayatana / GNOME AppIndicator).
    label: String,
    label_guide: String,
    session: FastSession,
    config: Config,
    cmd_tx: Sender<TrayCommand>,
}

impl ksni::Tray for NanuqTray {
    fn id(&self) -> String {
        "ca.voxelnorth.Nanuq".into()
    }

    fn title(&self) -> String {
        self.title.clone()
    }

    fn x_ayatana_label(&self) -> String {
        self.label.clone()
    }

    fn x_ayatana_label_guide(&self) -> String {
        self.label_guide.clone()
    }

    fn icon_name(&self) -> String {
        // Prefer icon_pixmap (emoji on transparent bg). Named theme icons still
        // have a white square and win over pixmap when both are set.
        String::new()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        tray_icon_pixmaps().to_vec()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.title.clone(),
            description: self.session.status_line(),
            icon_pixmap: tray_icon_pixmaps().to_vec(),
            ..Default::default()
        }
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::ApplicationStatus
    }

    fn status(&self) -> ksni::Status {
        match self.session.phase {
            SessionPhase::Idle => ksni::Status::Passive,
            SessionPhase::Active | SessionPhase::Completed => ksni::Status::Active,
        }
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let mut items: Vec<ksni::MenuItem<Self>> = Vec::new();
        let tx = self.cmd_tx.clone();

        items.push(
            StandardItem {
                label: self.title.clone(),
                enabled: false,
                ..Default::default()
            }
            .into(),
        );

        // End time for timed / completed sessions (menu rebuilds on open via update).
        if let Some(end_line) = self.session.tray_end_line() {
            items.push(
                StandardItem {
                    label: end_line,
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
        }
        if let Some(start) = self.session.local_start_label() {
            if self.session.has_start_time() {
                items.push(
                    StandardItem {
                        label: format!("Started {start}"),
                        enabled: false,
                        ..Default::default()
                    }
                    .into(),
                );
            }
        }

        items.push(ksni::MenuItem::Separator);

        if self.session.has_start_time() {
            if self.session.is_active() {
                let tx_stop = tx.clone();
                items.push(
                    StandardItem {
                        label: "Stop fast".into(),
                        icon_name: "media-playback-stop-symbolic".into(),
                        activate: Box::new(move |_| {
                            let _ = tx_stop.send(TrayCommand::Stop);
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }

            let tx_edit = tx.clone();
            let edit_label = match self.session.local_start_label() {
                Some(s) => format!("Edit start time… (now {s})"),
                None => "Edit start time…".into(),
            };
            items.push(
                StandardItem {
                    label: edit_label,
                    icon_name: "document-open-recent-symbolic".into(),
                    activate: Box::new(move |_| {
                        let _ = tx_edit.send(TrayCommand::EditStartTime);
                    }),
                    ..Default::default()
                }
                .into(),
            );

            if !self.session.is_active() {
                // Completed: allow dismiss via stop.
                let tx_stop = tx.clone();
                items.push(
                    StandardItem {
                        label: "Clear completed fast".into(),
                        activate: Box::new(move |_| {
                            let _ = tx_stop.send(TrayCommand::Stop);
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }
        } else {
            let tx_free = tx.clone();
            items.push(
                StandardItem {
                    label: "Start free fast (now)".into(),
                    icon_name: "media-playback-start-symbolic".into(),
                    activate: Box::new(move |_| {
                        let _ = tx_free.send(TrayCommand::StartCountUp);
                    }),
                    ..Default::default()
                }
                .into(),
            );

            let tx_free_custom = tx.clone();
            items.push(
                StandardItem {
                    label: "Start free fast from…".into(),
                    icon_name: "document-open-recent-symbolic".into(),
                    activate: Box::new(move |_| {
                        let _ = tx_free_custom.send(TrayCommand::OpenStartFree);
                    }),
                    ..Default::default()
                }
                .into(),
            );

            let tx_def = tx.clone();
            let def_label = format!(
                "Start {} timed fast (now)",
                format_duration_short(self.config.default_duration_secs)
            );
            items.push(
                StandardItem {
                    label: def_label,
                    activate: Box::new(move |_| {
                        let _ = tx_def.send(TrayCommand::StartDefaultTimed);
                    }),
                    ..Default::default()
                }
                .into(),
            );

            for &secs in &self.config.presets_secs {
                if secs == self.config.default_duration_secs {
                    continue;
                }
                let tx_p = tx.clone();
                let label = format!(
                    "Start {} timed fast (now)",
                    format_duration_short(secs)
                );
                items.push(
                    StandardItem {
                        label,
                        activate: Box::new(move |_| {
                            let _ = tx_p.send(TrayCommand::StartCountdown(secs));
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }

            let tx_custom = tx.clone();
            items.push(
                StandardItem {
                    label: "Custom timed fast…".into(),
                    activate: Box::new(move |_| {
                        let _ = tx_custom.send(TrayCommand::OpenCustomTimed);
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }

        items.push(ksni::MenuItem::Separator);

        let tx_settings = tx.clone();
        items.push(
            StandardItem {
                label: "Settings".into(),
                icon_name: "org.gnome.Settings-symbolic".into(),
                activate: Box::new(move |_| {
                    let _ = tx_settings.send(TrayCommand::OpenSettings);
                }),
                ..Default::default()
            }
            .into(),
        );

        let tx_quit = tx;
        items.push(
            StandardItem {
                label: "Quit".into(),
                icon_name: "window-close-symbolic".into(),
                activate: Box::new(move |_| {
                    let _ = tx_quit.send(TrayCommand::Quit);
                }),
                ..Default::default()
            }
            .into(),
        );

        items
    }
}

/// Spawn the StatusNotifierItem tray on a background thread.
pub fn spawn_tray(
    initial_session: FastSession,
    initial_config: Config,
) -> (Sender<TrayUpdate>, Receiver<TrayCommand>) {
    let (cmd_tx, cmd_rx) = mpsc::channel::<TrayCommand>();
    let (upd_tx, upd_rx) = mpsc::channel::<TrayUpdate>();

    let show_secs = initial_config.tray_show_seconds;
    let title = initial_session.tray_title(show_secs);
    let label = initial_session.tray_label(show_secs);
    let label_guide = FastSession::tray_label_guide(show_secs).to_string();

    thread::Builder::new()
        .name("nanuq-tray".into())
        .spawn(move || {
            let tray = NanuqTray {
                title,
                label,
                label_guide,
                session: initial_session,
                config: initial_config,
                cmd_tx,
            };

            let handle = match tray.assume_sni_available(true).spawn() {
                Ok(h) => h,
                Err(e) => {
                    error!("tray spawn failed: {e}");
                    while let Ok(u) = upd_rx.recv() {
                        if matches!(u, TrayUpdate::Shutdown) {
                            break;
                        }
                    }
                    return;
                }
            };

            info!("tray icon registered");

            loop {
                match upd_rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(TrayUpdate::Refresh {
                        title,
                        label,
                        label_guide,
                        session,
                        config,
                    }) => {
                        handle.update(|t: &mut NanuqTray| {
                            t.title = title;
                            t.label = label;
                            t.label_guide = label_guide;
                            t.session = session;
                            t.config = config;
                        });
                    }
                    Ok(TrayUpdate::Shutdown) => {
                        let _ = handle.shutdown();
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .expect("spawn tray thread");

    (upd_tx, cmd_rx)
}
