use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use ksni::blocking::TrayMethods;
use ksni::menu::StandardItem;
use tracing::{error, info};

use crate::config::{format_duration_short, Config};
use crate::timer::{FastSession, SessionPhase};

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
        session: FastSession,
        config: Config,
    },
    Shutdown,
}

struct NanuqTray {
    title: String,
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

    fn icon_name(&self) -> String {
        "ca.voxelnorth.Nanuq".into()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.title.clone(),
            description: self.session.status_line(),
            icon_name: "ca.voxelnorth.Nanuq".into(),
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

    let title = initial_session.tray_title(initial_config.tray_show_seconds);

    thread::Builder::new()
        .name("nanuq-tray".into())
        .spawn(move || {
            let tray = NanuqTray {
                title,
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
                        session,
                        config,
                    }) => {
                        handle.update(|t: &mut NanuqTray| {
                            t.title = title;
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
