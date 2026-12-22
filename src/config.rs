//! Mixer settings, stored as JSON in %APPDATA%\fastmixer\config.json.
//!
//! The engine watches this file and applies changes while it runs: gain and
//! mute changes apply at once, anything else restarts the audio streams.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Where an input strip gets its sound from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    /// A recording device such as a microphone. Empty name = Windows default mic.
    Mic { device: String },
    /// Everything that plays on one playback device (WASAPI loopback).
    /// Empty name = Windows default playback device.
    PlaybackDevice { device: String },
    /// Sound from every app except FastMixer itself (process loopback,
    /// Windows 10 2004 or later). Never feeds the mixer's own output back.
    AllApps,
    /// Sound from one app and its child processes, by exe name (e.g. "chrome.exe").
    App { exe: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Input {
    pub name: String,
    pub source: Source,
    pub gain_db: f32,
    pub mute: bool,
    /// Names of the outputs this input is sent to.
    pub send_to: Vec<String>,
}

impl Default for Input {
    fn default() -> Self {
        Input {
            name: "Input".into(),
            source: Source::Mic { device: String::new() },
            gain_db: 0.0,
            mute: false,
            send_to: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Output {
    pub name: String,
    /// Playback device name. Empty = Windows default playback device.
    pub device: String,
    pub gain_db: f32,
    pub mute: bool,
}

impl Default for Output {
    fn default() -> Self {
        Output { name: "Output".into(), device: String::new(), gain_db: 0.0, mute: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Target buffering per route in milliseconds. Lower = less delay,
    /// higher = fewer crackles on a busy PC.
    pub latency_ms: u32,
    pub inputs: Vec<Input>,
    pub outputs: Vec<Output>,
}

impl Default for Config {
    fn default() -> Self {
        Config { latency_ms: 30, inputs: Vec::new(), outputs: Vec::new() }
    }
}

impl Config {
    /// First-run setup for the main use: mic plus desktop sound into a call app.
    /// `cable` is the playback name of a virtual cable (e.g. "CABLE Input (VB-Audio
    /// Virtual Cable)") if one is installed; the call app then uses the matching
    /// recording device ("CABLE Output") as its microphone.
    pub fn call_preset(cable: Option<String>) -> Config {
        let out_name = "Call mic".to_string();
        let have_cable = cable.is_some();
        Config {
            latency_ms: 30,
            inputs: vec![
                Input {
                    name: "Mic".into(),
                    source: Source::Mic { device: String::new() },
                    send_to: vec![out_name.clone()],
                    ..Default::default()
                },
                Input {
                    name: "Desktop".into(),
                    source: Source::AllApps,
                    gain_db: -6.0,
                    send_to: vec![out_name.clone()],
                    ..Default::default()
                },
            ],
            outputs: vec![Output {
                name: out_name,
                device: cable.unwrap_or_default(),
                // With no cable found the output would go to the speakers and
                // you would hear your own mic, so start it muted.
                mute: !have_cable,
                ..Default::default()
            }],
        }
    }

    /// Same config with gains and mutes cleared. Two configs with the same
    /// shape can be switched without restarting the audio streams.
    pub fn shape(&self) -> Config {
        let mut c = self.clone();
        for i in &mut c.inputs {
            i.gain_db = 0.0;
            i.mute = false;
            i.name.clear();
        }
        for o in &mut c.outputs {
            o.gain_db = 0.0;
            o.mute = false;
        }
        c
    }

    pub fn load() -> Option<Config> {
        let text = std::fs::read_to_string(config_path()).ok()?;
        match serde_json::from_str(&text) {
            Ok(c) => Some(c),
            Err(e) => {
                log::error!("config.json is not valid, keeping the last good settings: {e}");
                None
            }
        }
    }

    /// Writes to a temp file and renames it, so the engine never reads half a file.
    pub fn save(&self) -> std::io::Result<()> {
        let path = config_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self).unwrap())?;
        std::fs::rename(&tmp, &path)
    }
}

pub fn data_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("fastmixer")
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

pub fn db_to_gain(db: f32) -> f32 {
    if db <= -60.0 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_json() {
        let c = Config::call_preset(Some("CABLE Input (VB-Audio Virtual Cable)".into()));
        let text = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&text).unwrap();
        assert_eq!(c, back);
        assert!(text.contains("\"type\":\"all_apps\""));
    }

    #[test]
    fn shape_ignores_gain_and_mute() {
        let a = Config::call_preset(None);
        let mut b = a.clone();
        b.inputs[0].gain_db = -10.0;
        b.outputs[0].mute = true;
        assert_eq!(a.shape(), b.shape());
        b.inputs[0].send_to.clear();
        assert_ne!(a.shape(), b.shape());
    }

    #[test]
    fn missing_fields_get_defaults() {
        let c: Config = serde_json::from_str(r#"{"inputs":[{"name":"Mic"}]}"#).unwrap();
        assert_eq!(c.latency_ms, 30);
        assert_eq!(c.inputs[0].source, Source::Mic { device: String::new() });
    }

    #[test]
    fn db_conversion() {
        assert_eq!(db_to_gain(-80.0), 0.0);
        assert!((db_to_gain(0.0) - 1.0).abs() < 1e-6);
        assert!((db_to_gain(-6.0) - 0.501).abs() < 1e-3);
    }
}
