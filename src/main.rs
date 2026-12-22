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

fn init_log(file_name: &str) {
    use simplelog::*;
    let dir = config::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let cfg = ConfigBuilder::new().set_time_format_rfc3339().build();
    if let Ok(f) = std::fs::File::create(dir.join(file_name)) {
        let _ = WriteLogger::init(LevelFilter::Info, cfg, f);
    }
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
        log::info!("FastMixer {} starting, args {:?}", env!("CARGO_PKG_VERSION"), args);
        win::app::run(t0, background);
    }
    #[cfg(not(windows))]
    {
        let _ = t0;
        eprintln!("The audio engine only runs on Windows. Opening the settings window for a look.");
        settings::run();
    }
}
