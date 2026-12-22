//! Level meters for the settings window, read from Windows' own peak meters
//! (IAudioMeterInformation) on the devices and app sessions involved, so the
//! audio process doesn't have to share anything with the window.

use super::procs;
use crate::config::{Config, Source};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use wasapi::{initialize_mta, AudioMeterInformation, DeviceEnumerator, Direction};

#[derive(Default, Clone)]
pub struct Levels {
    pub inputs: Vec<f32>,
    pub outputs: Vec<f32>,
}

pub struct Meters {
    pub levels: Arc<Mutex<Levels>>,
    config: Arc<Mutex<Config>>,
}

impl Meters {
    pub fn start(cfg: &Config, repaint: impl Fn() + Send + 'static) -> Meters {
        let levels = Arc::new(Mutex::new(Levels::default()));
        let config = Arc::new(Mutex::new(cfg.clone()));
        let (l, c) = (levels.clone(), config.clone());
        std::thread::Builder::new()
            .name("meters".into())
            .spawn(move || poll(l, c, repaint))
            .ok();
        Meters { levels, config }
    }

    pub fn set_config(&self, cfg: &Config) {
        if let Ok(mut c) = self.config.lock() {
            if *c != *cfg {
                *c = cfg.clone();
            }
        }
    }
}

fn device_meter(direction: Direction, name: &str) -> Option<AudioMeterInformation> {
    let en = DeviceEnumerator::new().ok()?;
    let dev = if name.is_empty() {
        en.get_default_device(direction).ok()?
    } else {
        let coll = en.get_device_collection(direction).ok()?;
        let n = coll.get_nbr_devices().ok()?;
        let mut found = None;
        for i in 0..n {
            let d = coll.get_device_at_index(i).ok()?;
            let f = d.get_friendlyname().unwrap_or_default();
            if f == name || (found.is_none() && f.to_lowercase().contains(&name.to_lowercase())) {
                let exact = f == name;
                found = Some(d);
                if exact {
                    break;
                }
            }
        }
        found?
    };
    dev.get_audiometerinformation().ok()
}

fn app_meter(exe: &str) -> Option<AudioMeterInformation> {
    let pids: Vec<u32> = procs::list()
        .into_iter()
        .filter(|p| p.exe.eq_ignore_ascii_case(exe))
        .map(|p| p.pid)
        .collect();
    if pids.is_empty() {
        return None;
    }
    let en = DeviceEnumerator::new().ok()?;
    let coll = en.get_device_collection(Direction::Render).ok()?;
    for i in 0..coll.get_nbr_devices().ok()? {
        let Ok(dev) = coll.get_device_at_index(i) else { continue };
        let Ok(sessions) = dev.get_iaudiosessionmanager().and_then(|m| m.get_audiosessionenumerator())
        else {
            continue;
        };
        for s in 0..sessions.get_count().unwrap_or(0) {
            let Ok(ctl) = sessions.get_session(s) else { continue };
            if pids.contains(&ctl.get_process_id().unwrap_or(0)) {
                if let Ok(m) = ctl.get_audiometerinformation() {
                    return Some(m);
                }
            }
        }
    }
    None
}

fn input_meter(source: &Source) -> Option<AudioMeterInformation> {
    match source {
        Source::Mic { device } => device_meter(Direction::Capture, device),
        Source::PlaybackDevice { device } => device_meter(Direction::Render, device),
        // Close enough for a meter: what the default speakers are playing.
        Source::AllApps => device_meter(Direction::Render, ""),
        Source::App { exe } => app_meter(exe),
    }
}

fn poll(levels: Arc<Mutex<Levels>>, config: Arc<Mutex<Config>>, repaint: impl Fn()) {
    let _ = initialize_mta();
    let mut built_for: Option<Config> = None;
    let mut ins: Vec<Option<AudioMeterInformation>> = Vec::new();
    let mut outs: Vec<Option<AudioMeterInformation>> = Vec::new();
    let mut ticks = 0u32;
    loop {
        let cfg = config.lock().map(|c| c.clone()).unwrap_or_default();
        // Rebuild when the setup changes, and every few seconds so devices
        // and apps that appear later get a meter too.
        if built_for.as_ref() != Some(&cfg) || ticks % 100 == 0 {
            ins = cfg.inputs.iter().map(|i| input_meter(&i.source)).collect();
            outs = cfg
                .outputs
                .iter()
                .map(|o| device_meter(Direction::Render, &o.device))
                .collect();
            built_for = Some(cfg.clone());
        }
        let read = |m: &Option<AudioMeterInformation>| {
            m.as_ref().and_then(|m| m.get_peak_value().ok()).unwrap_or(0.0)
        };
        let new = Levels {
            inputs: ins.iter().map(read).collect(),
            outputs: outs.iter().map(read).collect(),
        };
        if let Ok(mut l) = levels.lock() {
            *l = new;
        }
        repaint();
        ticks = ticks.wrapping_add(1);
        std::thread::sleep(Duration::from_millis(40));
    }
}
