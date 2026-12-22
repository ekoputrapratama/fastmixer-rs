//! Lists for the settings window: devices, and apps that are playing sound.

use wasapi::{initialize_mta, DeviceEnumerator, Direction};

pub fn names(direction: Direction) -> Vec<String> {
    let _ = initialize_mta();
    let mut out = Vec::new();
    let Ok(en) = DeviceEnumerator::new() else { return out };
    let Ok(coll) = en.get_device_collection(direction) else { return out };
    let n = coll.get_nbr_devices().unwrap_or(0);
    for i in 0..n {
        if let Ok(name) = coll.get_device_at_index(i).and_then(|d| d.get_friendlyname()) {
            out.push(name);
        }
    }
    out.sort();
    out
}

pub fn playback() -> Vec<String> {
    names(Direction::Render)
}

pub fn recording() -> Vec<String> {
    names(Direction::Capture)
}

/// Exe names of apps that have a sound session on any playback device.
pub fn apps_with_sound() -> Vec<String> {
    let _ = initialize_mta();
    let exes = super::procs::exe_names();
    let mut out: Vec<String> = Vec::new();
    let Ok(en) = DeviceEnumerator::new() else { return out };
    let Ok(coll) = en.get_device_collection(Direction::Render) else { return out };
    for i in 0..coll.get_nbr_devices().unwrap_or(0) {
        let Ok(dev) = coll.get_device_at_index(i) else { continue };
        let Ok(mgr) = dev.get_iaudiosessionmanager() else { continue };
        let Ok(sessions) = mgr.get_audiosessionenumerator() else { continue };
        for s in 0..sessions.get_count().unwrap_or(0) {
            let Ok(ctl) = sessions.get_session(s) else { continue };
            let Ok(pid) = ctl.get_process_id() else { continue };
            if pid == 0 || pid == std::process::id() {
                continue;
            }
            if let Some(exe) = exes.get(&pid) {
                if !out.iter().any(|e| e.eq_ignore_ascii_case(exe)) {
                    out.push(exe.clone());
                }
            }
        }
    }
    out.sort_by_key(|e| e.to_lowercase());
    out
}

/// A virtual cable's playback side, if one is installed (VB-Cable or similar).
pub fn find_cable() -> Option<String> {
    playback().into_iter().find(|n| crate::config::is_cable(n))
}

/// Windows' current default playback device.
pub fn default_playback() -> Option<String> {
    let _ = initialize_mta();
    DeviceEnumerator::new()
        .ok()?
        .get_default_device(Direction::Render)
        .ok()?
        .get_friendlyname()
        .ok()
}

/// The starting setup that fits this PC's devices.
pub fn preset() -> crate::config::Config {
    crate::config::Config::preset_for(default_playback().as_deref(), &playback())
}
