//! FastMixer: a light audio mixer for Windows that is ready right after sign-in.
//!
//! `fastmixer`              start the audio engine (if not running) and open the window
//! `fastmixer --background` start the audio engine only (used at sign-in)
//! `fastmixer --settings`   open only the settings window

#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod config;
mod dsp;
mod settings;
#[cfg(windows)]
mod win;

pub const WINDOW_TITLE: &str = "FastMixer";

/// Starts the log file. The previous run's log is kept next to it as
/// `<name>.prev.log`, so a run at sign-in that went wrong can still be read
/// after FastMixer has been started again by hand.
fn init_log(file_name: &str) {
    use simplelog::*;
    let dir = config::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(file_name);
    if path.exists() {
        let _ = std::fs::rename(&path, path.with_extension("prev.log"));
    }
    let cfg = ConfigBuilder::new().set_time_format_rfc3339().build();
    if let Ok(f) = std::fs::File::create(&path) {
        let _ = WriteLogger::init(LevelFilter::Info, cfg, f);
    }
    log_panics();
}

/// A windowed app has no console, so without this a crash leaves no trace.
fn log_panics() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let what = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let at = info.location().map(|l| l.to_string()).unwrap_or_default();
        log::error!("Crash in thread '{}': {what} (at {at})", thread.name().unwrap_or("?"));
        log::logger().flush();
        default(info);
    }));
}

fn main() {
    let t0 = std::time::Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |a: &str| args.iter().any(|x| x == a);

    if has("--settings") {
        init_log("settings.log");
        #[cfg(windows)]
        if !win::app::claim_single_instance("Local\\FastMixerSettings") {
            win::app::focus_settings();
            return;
        }
        settings::run();
        return;
    }

    #[cfg(windows)]
    {
        let background = win::startup::launched_at_sign_in(has("--background"));
        if !win::app::claim_single_instance(win::app::ENGINE_MUTEX) {
            // Already running: a normal launch (Start menu, double-click)
            // means the user wants the window.
            if !background {
                win::app::open_settings();
            }
            return;
        }
        init_log("fastmixer.log");
        log::info!(
            "FastMixer {} starting, args {:?}, at sign-in: {background}, Store/MSIX install: {}",
            env!("CARGO_PKG_VERSION"),
            args,
            win::startup::is_packaged()
        );
        win::app::run(t0, background);
    }
    #[cfg(not(windows))]
    {
        let _ = t0;
        eprintln!("The audio engine only runs on Windows. Opening the settings window for a look.");
        settings::run();
    }
}
