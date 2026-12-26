//! The background process: starts the audio engine first, then a tray icon,
//! then watches the config file for changes made in the settings window.

use super::{devices, engine::Engine, startup};
use crate::config::{config_path, Config};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, FindWindowW, MsgWaitForMultipleObjects, PeekMessageW, SetForegroundWindow,
    ShowWindow, TranslateMessage, MSG, PM_REMOVE, QS_ALLINPUT, SW_RESTORE, WM_QUIT,
};

pub const WINDOW_TITLE: &str = "FastMixer";

/// Returns false if another process already holds this name.
pub fn claim_single_instance(name: &str) -> bool {
    let w: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, w.as_ptr());
        // The handle is kept open (leaked) for the life of the process on purpose.
        !(h.is_null() || GetLastError() == ERROR_ALREADY_EXISTS)
    }
}

/// Brings an open settings window to the front. Returns false if none is open.
pub fn focus_settings() -> bool {
    let title: Vec<u16> = WINDOW_TITLE.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if hwnd.is_null() {
            return false;
        }
        ShowWindow(hwnd, SW_RESTORE);
        SetForegroundWindow(hwnd);
        true
    }
}

pub fn open_settings() {
    if focus_settings() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Err(e) = std::process::Command::new(exe).arg("--settings").spawn() {
            log::error!("Could not open settings: {e}");
        }
    }
}

fn config_mtime() -> Option<SystemTime> {
    std::fs::metadata(config_path()).and_then(|m| m.modified()).ok()
}

pub const ENGINE_MUTEX: &str = "Local\\FastMixerEngine";

/// Runs the engine process. The caller has already claimed [ENGINE_MUTEX].
/// `background`: started at sign-in, so don't open any window.
pub fn run(t0: Instant, background: bool) {
    let first_run = !config_path().exists();
    let cfg = match Config::load() {
        Some(c) => c,
        None => {
            // Looked up on a helper thread so this thread's COM mode stays free for the tray.
            let c = std::thread::spawn(devices::preset)
                .join()
                .unwrap_or_else(|_| Config::call_preset(None));
            log::info!("First run setup: {:?}", c);
            if let Err(e) = c.save() {
                log::error!("Could not save first config: {e}");
            }
            c
        }
    };
    let master_mute = Arc::new(AtomicBool::new(false));

    // Audio first: everything else can wait.
    let mut engine = Some(Engine::start(&cfg, master_mute.clone(), t0));
    let mut current = cfg;
    let mut mtime = config_mtime();
    log::info!("Engine up {} ms after launch", t0.elapsed().as_millis());

    // The Store version leaves this to you (Microsoft's rules); the plain
    // download turns it on, since starting at sign-in is its whole point.
    if first_run && !startup::is_packaged() {
        let note = startup::enable();
        log::info!("First run: {note}");
    }

    let settings = MenuItem::new("Open FastMixer", true, None);
    let mute = CheckMenuItem::new("Mute all outputs", true, false, None);
    let restart = MenuItem::new("Restart audio", true, None);
    let auto = CheckMenuItem::new("Start with Windows", true, startup::is_enabled(), None);
    let quit = MenuItem::new("Quit", true, None);
    let menu = Menu::new();
    let _ = menu.append_items(&[
        &settings,
        &mute,
        &restart,
        &PredefinedMenuItem::separator(),
        &auto,
        &PredefinedMenuItem::separator(),
        &quit,
    ]);
    let _tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("FastMixer")
        .with_icon(tray_icon_image())
        .build()
        .map_err(|e| log::error!("Tray icon failed: {e}"))
        .ok();
    log::info!("Tray ready {} ms after launch", t0.elapsed().as_millis());

    if first_run || !background {
        open_settings();
    }

    let mut last_poll = Instant::now();
    'outer: loop {
        unsafe {
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 200, QS_ALLINPUT);
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    break 'outer;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == settings.id() {
                open_settings();
            } else if ev.id == mute.id() {
                master_mute.store(mute.is_checked(), Ordering::Relaxed);
            } else if ev.id == restart.id() {
                if let Some(e) = engine.take() {
                    e.stop();
                }
                engine = Some(Engine::start(&current, master_mute.clone(), Instant::now()));
            } else if ev.id == auto.id() {
                if auto.is_checked() {
                    startup::enable();
                } else {
                    startup::disable();
                }
                auto.set_checked(startup::is_enabled());
            } else if ev.id == quit.id() {
                break 'outer;
            }
        }
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } = ev {
                open_settings();
            }
        }

        if last_poll.elapsed() >= Duration::from_millis(200) {
            last_poll = Instant::now();
            let m = config_mtime();
            if m != mtime {
                mtime = m;
                if let Some(new) = Config::load() {
                    if new != current {
                        let applied = engine.as_ref().map(|e| e.apply_levels(&new)).unwrap_or(false);
                        if !applied {
                            log::info!("Routing changed, restarting audio");
                            if let Some(e) = engine.take() {
                                e.stop();
                            }
                            engine = Some(Engine::start(&new, master_mute.clone(), Instant::now()));
                        }
                        current = new;
                    }
                }
            }
        }
    }

    if let Some(e) = engine.take() {
        e.stop();
    }
    log::info!("Quit");
}

/// A 32x32 tray icon drawn in code: three mixer faders on a dark rounded square.
fn tray_icon_image() -> Icon {
    let n = 32usize;
    let mut px = vec![0u8; n * n * 4];
    let set = |px: &mut Vec<u8>, x: usize, y: usize, c: [u8; 4]| {
        let i = (y * n + x) * 4;
        px[i..i + 4].copy_from_slice(&c);
    };
    for y in 0..n {
        for x in 0..n {
            // Rounded corners, radius 6.
            let (cx, cy) = (x.clamp(6, n - 7) as f32, y.clamp(6, n - 7) as f32);
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            if d <= 6.0 {
                set(&mut px, x, y, [28, 32, 44, 255]);
            }
        }
    }
    let knobs = [(9usize, 18usize), (16, 10), (23, 21)];
    for (x, ky) in knobs {
        for y in 6..26 {
            set(&mut px, x, y, [120, 130, 150, 255]);
        }
        for dy in 0..4 {
            for dx in 0..6 {
                set(&mut px, x - 3 + dx, ky - 2 + dy, [64, 220, 190, 255]);
            }
        }
    }
    Icon::from_rgba(px, n as u32, n as u32).expect("icon")
}

/// True while the audio engine process is running.
pub fn engine_running() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::OpenMutexW;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    let w: Vec<u16> = ENGINE_MUTEX.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let h = OpenMutexW(SYNCHRONIZE, 0, w.as_ptr());
        if h.is_null() {
            false
        } else {
            CloseHandle(h);
            true
        }
    }
}

pub fn start_engine() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--background").spawn();
    }
}
