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

    /// Voicemeeter-style setup, for when Windows' default playback device is
    /// the virtual cable: every app already plays into the cable, so the
    /// call hears it without FastMixer's help. FastMixer adds your mic to the
    /// cable and plays all app sound (except its own) to your headphones.
    pub fn cable_default_preset(cable: String, headphones: Option<String>) -> Config {
        let (call, phones) = ("Call mic".to_string(), "Headphones".to_string());
        Config {
            latency_ms: 30,
            inputs: vec![
                Input {
                    name: "Mic".into(),
                    source: Source::Mic { device: String::new() },
                    send_to: vec![call.clone()],
                    ..Default::default()
                },
                Input {
                    name: "Desktop".into(),
                    source: Source::AllApps,
                    send_to: vec![phones.clone()],
                    ..Default::default()
                },
            ],
            outputs: vec![
                Output {
                    name: phones,
                    // Muted until a real device is known, so it can't play
                    // back into the cable.
                    mute: headphones.is_none(),
                    device: headphones.unwrap_or_default(),
                    ..Default::default()
                },
                Output { name: call, device: cable, ..Default::default() },
            ],
        }
    }

    /// The right starting setup for this PC.
    /// `default_playback` is Windows' current default playback device and
    /// `playback` every playback device.
    pub fn preset_for(default_playback: Option<&str>, playback: &[String]) -> Config {
        let cable = playback.iter().find(|n| is_cable(n)).cloned();
        match (cable, default_playback) {
            (Some(cable), Some(def)) if is_cable(def) => {
                let phones = playback.iter().find(|n| !is_cable(n)).cloned();
                Config::cable_default_preset(cable, phones)
            }
            (cable, _) => Config::call_preset(cable),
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

/// Windows' playback devices as (id, name), in Windows' order, and the id of
/// the default one. Used to find sends that would play a sound twice.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaybackDevices {
    pub list: Vec<(String, String)>,
    pub default: Option<String>,
}

impl PlaybackDevices {
    /// The id of the device a strip's device name means, matched the way the
    /// engine opens it: empty = Windows default, else the exact name, else the
    /// first device whose name contains it.
    pub fn resolve(&self, name: &str) -> Option<&str> {
        if name.is_empty() {
            return self.default.as_deref();
        }
        let (i, _) = best_device(name, self.list.iter().map(|(_, n)| n.as_str()))?;
        Some(self.list[i].0.as_str())
    }

    /// True when sending `input` to `output` would play a sound on a device
    /// that already plays it:
    /// - apps' sound sent to the device Windows already plays apps on (you
    ///   would hear every sound twice, the second copy a little late), or
    /// - a playback device's own sound sent back into it (an echo loop).
    pub fn plays_twice(&self, input: &Input, output: &Output) -> bool {
        let Some(out) = self.resolve(&output.device) else { return false };
        match &input.source {
            Source::AllApps | Source::App { .. } => self.default.as_deref() == Some(out),
            Source::PlaybackDevice { device } => self.resolve(device) == Some(out),
            Source::Mic { .. } => false,
        }
    }
}

/// How well a device name Windows reports fits the name saved in a strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NameMatch {
    /// Only contains the saved name, so it may be another device (e.g. the
    /// headphones while the speakers are off). Kept only until a better one shows up.
    Loose,
    /// The same device under the number Windows adds when it is plugged into
    /// another port: "Speakers (2- USB Audio)" for "Speakers (USB Audio)".
    Renumbered,
    Exact,
}

/// Lowercase, without Windows' "2- " style numbering.
fn plain_name(name: &str) -> String {
    let lower = name.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut rest = lower.as_str();
    while let Some(c) = rest.chars().next() {
        let at_start = out.is_empty() || out.ends_with('(');
        if at_start && c.is_ascii_digit() {
            let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
            if rest[digits..].starts_with("- ") {
                rest = &rest[digits + 2..];
                continue;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

pub fn name_match(saved: &str, actual: &str) -> Option<NameMatch> {
    if saved == actual {
        return Some(NameMatch::Exact);
    }
    let (saved, actual) = (plain_name(saved), plain_name(actual));
    if saved == actual {
        Some(NameMatch::Renumbered)
    } else if actual.contains(&saved) {
        Some(NameMatch::Loose)
    } else {
        None
    }
}

/// The index of the device that best fits `saved`, and how well. The first
/// one wins a tie, as Windows lists them.
pub fn best_device<'a>(saved: &str, names: impl Iterator<Item = &'a str>) -> Option<(usize, NameMatch)> {
    let mut best: Option<(usize, NameMatch)> = None;
    for (i, n) in names.enumerate() {
        if let Some(m) = name_match(saved, n) {
            if best.is_none_or(|(_, b)| m > b) {
                best = Some((i, m));
            }
        }
    }
    best
}

/// True for the playback side of a virtual cable (VB-Cable and similar).
pub fn is_cable(device: &str) -> bool {
    let l = device.to_lowercase();
    l.contains("cable input") || l.contains("virtual cable") || l.contains("vb-audio")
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
    fn picks_preset_from_default_device() {
        let devs = vec![
            "Speakers (Realtek(R) Audio)".to_string(),
            "CABLE Input (VB-Audio Virtual Cable)".to_string(),
        ];
        // Windows plays into the cable: desktop to headphones, mic to the call only.
        let c = Config::preset_for(Some("CABLE Input (VB-Audio Virtual Cable)"), &devs);
        assert_eq!(c.outputs[0].device, "Speakers (Realtek(R) Audio)");
        assert!(!c.outputs[0].mute);
        assert_eq!(c.outputs[1].device, "CABLE Input (VB-Audio Virtual Cable)");
        assert_eq!(c.inputs[0].send_to, vec!["Call mic"]);
        assert_eq!(c.inputs[1].send_to, vec!["Headphones"]);
        // Windows plays to the speakers: both into the call.
        let c = Config::preset_for(Some("Speakers (Realtek(R) Audio)"), &devs);
        assert_eq!(c.outputs.len(), 1);
        assert_eq!(c.inputs[1].send_to, vec!["Call mic"]);
        // No cable at all: call output starts muted.
        let c = Config::preset_for(Some("Speakers"), &["Speakers".to_string()]);
        assert!(c.outputs[0].mute);
    }

    fn devs(default: &str) -> PlaybackDevices {
        PlaybackDevices {
            list: vec![
                ("spk".into(), "Speakers (Realtek(R) Audio)".into()),
                ("cab".into(), "CABLE Input (VB-Audio Virtual Cable)".into()),
                ("bt".into(), "Headphones (Soundcore)".into()),
            ],
            default: Some(default.into()),
        }
    }

    #[test]
    fn finds_sends_that_play_twice() {
        let phones = |device: &str| Output { name: "Headphones".into(), device: device.into(), ..Default::default() };
        let desktop = Input { source: Source::AllApps, ..Default::default() };
        let app = Input { source: Source::App { exe: "chrome.exe".into() }, ..Default::default() };
        let mic = Input::default();
        let speakers = phones("Speakers (Realtek(R) Audio)");

        // Windows plays into the cable: desktop to the speakers is the only copy.
        let d = devs("cab");
        assert!(!d.plays_twice(&desktop, &speakers));
        // Windows default switched to the speakers: apps already play there.
        let d = devs("spk");
        assert!(d.plays_twice(&desktop, &speakers));
        assert!(d.plays_twice(&app, &speakers));
        assert!(d.plays_twice(&desktop, &phones("Speakers"))); // partial name
        assert!(d.plays_twice(&desktop, &phones(""))); // follows the default
        assert!(!d.plays_twice(&desktop, &phones("Headphones (Soundcore)")));
        assert!(!d.plays_twice(&mic, &speakers));
        // Loopback of the default device sent to that device by name.
        let loop_default = Input { source: Source::PlaybackDevice { device: String::new() }, ..Default::default() };
        assert!(d.plays_twice(&loop_default, &speakers));
        assert!(!d.plays_twice(&loop_default, &phones("CABLE Input")));
        // A device that isn't there can't play anything twice.
        assert!(!d.plays_twice(&desktop, &phones("USB DAC")));
    }

    #[test]
    fn matches_device_names() {
        assert_eq!(name_match("Speakers (USB Audio)", "Speakers (USB Audio)"), Some(NameMatch::Exact));
        assert_eq!(name_match("Speakers (USB Audio)", "Speakers (2- USB Audio)"), Some(NameMatch::Renumbered));
        assert_eq!(name_match("Speakers (3- USB Audio)", "Speakers (USB Audio)"), Some(NameMatch::Renumbered));
        assert_eq!(name_match("Speakers", "Speakers (Realtek(R) Audio)"), Some(NameMatch::Loose));
        assert_eq!(name_match("Speakers (USB Audio)", "Headphones (Realtek(R) Audio)"), None);
        assert_eq!(plain_name("Speakers (2- USB Audio 5.1)"), "speakers (usb audio 5.1)");
        // The speakers win over a looser match as soon as they are there.
        let names = ["Headphones (Speakers Hub)", "Speakers Hub"];
        assert_eq!(best_device("Speakers Hub", names.into_iter()), Some((1, NameMatch::Exact)));
        assert_eq!(best_device("Speakers Hub", names[..1].iter().copied()), Some((0, NameMatch::Loose)));
        assert_eq!(best_device("USB DAC", names.into_iter()), None);
    }

    #[test]
    fn db_conversion() {
        assert_eq!(db_to_gain(-80.0), 0.0);
        assert!((db_to_gain(0.0) - 1.0).abs() < 1e-6);
        assert!((db_to_gain(-6.0) - 0.501).abs() < 1e-3);
    }
}
