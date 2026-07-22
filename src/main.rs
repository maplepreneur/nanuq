mod app;
mod config;
mod history;
mod notify;
mod paths;
mod settings_ui;
mod state;
mod timer;
mod tray;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let mut opts = app::LaunchOpts::default();
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--background" | "-b" => opts.background = true,
            "--help" | "-h" => {
                print_help();
                return;
            }
            "--version" | "-V" => {
                println!("nanuq {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            other => {
                eprintln!("unknown argument: {other}");
                print_help();
                std::process::exit(2);
            }
        }
    }

    // GtkApplication provides single-instance via the application id.
    let code = app::run(opts);
    std::process::exit(code.into());
}

fn print_help() {
    println!(
        "\
Nanuq — Canadian fasting tracker for GNOME / Zorin OS

Usage:
  nanuq [OPTIONS]

Options:
  -b, --background   Start in tray only (used for login autostart)
  -h, --help         Show this help
  -V, --version      Show version

Session state is saved under ~/.config/nanuq/state.json using wall-clock
timestamps, so free and timed fasts survive sleep, logout, and reboot."
    );
}
