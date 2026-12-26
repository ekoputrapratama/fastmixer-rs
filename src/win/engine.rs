//! The audio engine: one thread per input, one per output, connected by a
//! ring buffer for every input→output send. All streams are opened as 48 kHz
//! stereo float and Windows converts to and from each device's own format.

use crate::config::{best_device, Config, Input, NameMatch, Output, PlaybackDevices, Source};
use crate::dsp::{self, Level, RouteReader, RouteWriter, CHANNELS, RATE};
use std::error::Error;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use wasapi::{
    initialize_mta, AudioClient, DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat,
};

type Res<T> = Result<T, Box<dyn Error>>;

pub struct Engine {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    inputs: Vec<Arc<Level>>,
    outputs: Vec<Arc<Level>>,
    shape: Config,
}

impl Engine {
    pub fn start(cfg: &Config, master_mute: Arc<AtomicBool>, t0: Instant) -> Engine {
        let stop = Arc::new(AtomicBool::new(false));
        let inputs: Vec<Arc<Level>> =
            cfg.inputs.iter().map(|i| Arc::new(Level::new(i.gain_db, i.mute))).collect();
        let outputs: Vec<Arc<Level>> =
            cfg.outputs.iter().map(|o| Arc::new(Level::new(o.gain_db, o.mute))).collect();

        let mut writers: Vec<Vec<RouteWriter>> = cfg.inputs.iter().map(|_| Vec::new()).collect();
        let mut readers: Vec<Vec<Feed>> = cfg.outputs.iter().map(|_| Vec::new()).collect();
        // Every send, so the watcher can pause the ones that would play a sound twice.
        let mut sends: Vec<(usize, usize, Arc<AtomicBool>)> = Vec::new();
        for (i, input) in cfg.inputs.iter().enumerate() {
            for (o, output) in cfg.outputs.iter().enumerate() {
                if !input.send_to.iter().any(|n| n == &output.name) {
                    continue;
                }
                if feeds_back(input, output) {
                    log::warn!(
                        "Skipping {} -> {}: it would play the device's own sound back into it",
                        input.name,
                        output.name
                    );
                    continue;
                }
                let (w, r) = dsp::route(cfg.latency_ms);
                let paused = Arc::new(AtomicBool::new(false));
                writers[i].push(w);
                readers[o].push(Feed { reader: r, paused: paused.clone() });
                sends.push((i, o, paused));
            }
        }

        let mut threads = Vec::new();
        if !sends.is_empty() {
            // Look at Windows' default device before any sound plays, so a
            // send that would double the sound never starts. Waits only briefly.
            let (ready_tx, ready_rx) = std::sync::mpsc::channel();
            let (c, stop) = (cfg.clone(), stop.clone());
            threads.push(spawn("default device watch", move || watch_devices(c, sends, stop, ready_tx)));
            let _ = ready_rx.recv_timeout(Duration::from_millis(300));
        }
        // Outputs first, so they are ready by the time the first sound arrives.
        for ((output, level), rs) in cfg.outputs.iter().zip(&outputs).zip(readers) {
            if rs.is_empty() {
                continue;
            }
            let (output, level, stop, mm) =
                (output.clone(), level.clone(), stop.clone(), master_mute.clone());
            threads.push(spawn(&output.name.clone(), move || {
                output_thread(output, rs, level, mm, stop, t0)
            }));
        }
        for ((input, level), ws) in cfg.inputs.iter().zip(&inputs).zip(writers) {
            if ws.is_empty() {
                continue;
            }
            let (input, level, stop) = (input.clone(), level.clone(), stop.clone());
            threads.push(spawn(&input.name.clone(), move || input_thread(input, ws, level, stop, t0)));
        }
        log::info!("Engine started {} audio threads", threads.len());
        Engine { stop, threads, inputs, outputs, shape: cfg.shape() }
    }

    /// Applies a new config. Returns false if the routing changed and the
    /// engine has to be restarted instead.
    pub fn apply_levels(&self, cfg: &Config) -> bool {
        if cfg.shape() != self.shape {
            return false;
        }
        for (l, i) in self.inputs.iter().zip(&cfg.inputs) {
            l.set(i.gain_db, i.mute);
        }
        for (l, o) in self.outputs.iter().zip(&cfg.outputs) {
            l.set(o.gain_db, o.mute);
        }
        true
    }

    /// Stops every audio thread. A thread stuck inside Windows (opening a
    /// device that is still connecting can block for a long time) is left to
    /// finish on its own after a short wait, so it can't freeze the tray menu
    /// or the next engine start.
    pub fn stop(self) {
        self.stop.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut threads = self.threads;
        while !threads.is_empty() && Instant::now() < deadline {
            let (done, running): (Vec<_>, Vec<_>) = threads.into_iter().partition(|t| t.is_finished());
            for t in done {
                let _ = t.join();
            }
            threads = running;
            if !threads.is_empty() {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        for t in threads {
            log::warn!(
                "Audio thread '{}' did not stop in time (stuck in Windows); leaving it to end on its own",
                t.thread().name().unwrap_or("?")
            );
        }
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    std::thread::Builder::new().name(name.to_string()).spawn(f).expect("spawn audio thread")
}

/// One input's sound waiting to be mixed into an output.
struct Feed {
    reader: RouteReader,
    /// Set while this send would play a sound on a device that already plays
    /// it (see [PlaybackDevices::plays_twice]). The output keeps reading it,
    /// silently, so it picks up at once when it's needed again.
    paused: Arc<AtomicBool>,
}

impl Feed {
    fn mix_into(&mut self, out: &mut [f32]) {
        let gain = if self.paused.load(Ordering::Relaxed) { 0.0 } else { 1.0 };
        self.reader.mix_into(out, gain);
    }
}

/// Windows' active playback devices and its default one, or None if Windows
/// can't list them right now.
fn playback_devices() -> Option<PlaybackDevices> {
    let en = DeviceEnumerator::new().ok()?;
    let coll = en.get_device_collection(Direction::Render).ok()?;
    let mut list = Vec::new();
    for i in 0..coll.get_nbr_devices().ok()? {
        // Skip a device Windows can't describe yet instead of giving up on all.
        let Ok(dev) = coll.get_device_at_index(i) else { continue };
        let Ok(id) = dev.get_id() else { continue };
        list.push((id, dev.get_friendlyname().unwrap_or_default()));
    }
    let default = en.get_default_device(Direction::Render).ok().and_then(|d| d.get_id().ok());
    Some(PlaybackDevices { list, default })
}

/// Pauses and resumes sends as Windows' default playback device changes.
///
/// With CABLE Input as the Windows default, apps play into the cable and
/// "Desktop -> Headphones" is the only way their sound reaches your ears. If
/// the default is switched to the headphones or speakers themselves, apps
/// play there directly, and the same send would play every sound a second
/// time, a few milliseconds late. The send is paused for as long as that lasts.
fn watch_devices(
    cfg: Config,
    sends: Vec<(usize, usize, Arc<AtomicBool>)>,
    stop: Arc<AtomicBool>,
    ready: std::sync::mpsc::Sender<()>,
) {
    let _ = initialize_mta();
    let mut last: Option<PlaybackDevices> = None;
    let mut ready = Some(ready);
    while !stop.load(Ordering::Relaxed) {
        if let Some(devs) = playback_devices() {
            if last.as_ref() != Some(&devs) {
                let default_name = devs
                    .default
                    .as_ref()
                    .and_then(|id| devs.list.iter().find(|(i, _)| i == id))
                    .map(|(_, n)| n.clone())
                    .unwrap_or_default();
                for (i, o, paused) in &sends {
                    let (input, output) = (&cfg.inputs[*i], &cfg.outputs[*o]);
                    let twice = devs.plays_twice(input, output);
                    if paused.swap(twice, Ordering::Relaxed) != twice {
                        if twice {
                            log::info!(
                                "Paused {} -> {}: Windows already plays this sound on '{}'",
                                input.name,
                                output.name,
                                default_name
                            );
                        } else {
                            log::info!("Resumed {} -> {}", input.name, output.name);
                        }
                    }
                }
                last = Some(devs);
            }
        }
        if let Some(tx) = ready.take() {
            let _ = tx.send(());
        }
        sleep_unless_stopped(&stop, Duration::from_millis(500));
    }
}

/// Loopback of a playback device sent back into that same device would echo forever.
fn feeds_back(input: &Input, output: &Output) -> bool {
    matches!(&input.source, Source::PlaybackDevice { device } if *device == output.device)
}

fn format() -> WaveFormat {
    WaveFormat::new(32, 32, SampleType::Float, RATE as usize, CHANNELS, None)
}

/// Asks Windows to schedule this thread like a pro audio app (MMCSS).
fn boost_thread() {
    use windows_sys::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
    let name: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
    let mut task = 0u32;
    unsafe {
        AvSetMmThreadCharacteristicsW(name.as_ptr(), &mut task);
    }
}

/// Opens the device a strip names, and says how well the name fit (see [NameMatch]).
fn device_client(direction: Direction, name: &str) -> Res<(AudioClient, NameMatch)> {
    if name.is_empty() {
        // Follows the Windows default device when it changes.
        return Ok((AudioClient::new_default_device_client(direction)?, NameMatch::Exact));
    }
    let en = DeviceEnumerator::new()?;
    let coll = en.get_device_collection(direction)?;
    let mut devs = Vec::new();
    for i in 0..coll.get_nbr_devices()? {
        // One device in an odd state (common right after sign-in) shouldn't
        // stop us from finding the others.
        let Ok(dev) = coll.get_device_at_index(i) else { continue };
        let Ok(fname) = dev.get_friendlyname() else { continue };
        devs.push((dev, fname));
    }
    match best_device(name, devs.iter().map(|(_, n)| n.as_str())) {
        Some((i, m)) => {
            if m != NameMatch::Exact {
                log::info!("'{name}' is not there by that exact name; using '{}' ({m:?})", devs[i].1);
            }
            Ok((devs[i].0.get_iaudioclient()?, m))
        }
        // The device list is part of the message, so the log shows it again
        // whenever a device comes or goes.
        None => {
            let present: Vec<&str> = devs.iter().map(|(_, n)| n.as_str()).collect();
            Err(format!("'{name}' is not connected (connected now: {})", present.join(", ")).into())
        }
    }
}

/// How well the best device for `name` fits right now, if any is there.
fn best_match_now(direction: Direction, name: &str) -> Option<NameMatch> {
    let en = DeviceEnumerator::new().ok()?;
    let coll = en.get_device_collection(direction).ok()?;
    let names: Vec<String> = (0..coll.get_nbr_devices().ok()?)
        .filter_map(|i| coll.get_device_at_index(i).ok()?.get_friendlyname().ok())
        .collect();
    best_device(name, names.iter().map(|n| n.as_str())).map(|(_, m)| m)
}

/// Runs `f` (opening a device), and notes in the log when Windows took long.
fn timed<T>(what: &str, f: impl FnOnce() -> Res<T>) -> Res<T> {
    let start = Instant::now();
    let out = f();
    let ms = start.elapsed().as_millis();
    if ms >= 1000 {
        log::warn!("Opening {what} took {ms} ms");
    }
    out
}

/// Runs one try at opening and running a strip, catching a crash so one
/// device can never stop the others or the whole mixer. Returns false if it crashed.
fn guarded(what: &str, f: impl FnOnce()) -> bool {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(()) => true,
        Err(_) => {
            log::error!("{what} crashed (details above); trying again");
            false
        }
    }
}

/// How long to wait between tries when a device or app isn't there yet.
/// At sign-in Windows can take a few seconds to bring audio devices up.
const RETRY: Duration = Duration::from_millis(500);

fn sleep_unless_stopped(stop: &AtomicBool, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

// ---------- inputs ----------

struct OpenedInput {
    client: AudioClient,
    /// For an app's sound: the process we capture, to notice when it closes.
    app_pid: Option<u32>,
}

fn open_input(input: &Input) -> Res<OpenedInput> {
    let fmt = format();
    let (mut client, app_pid, buffer) = match &input.source {
        Source::Mic { device } => (device_client(Direction::Capture, device)?.0, None, 200_000),
        // A render device opened for capture = loopback of what it plays.
        Source::PlaybackDevice { device } => (device_client(Direction::Render, device)?.0, None, 200_000),
        Source::AllApps => {
            // Exclude our own process tree, so the mixer never hears itself.
            let me = std::process::id();
            (AudioClient::new_application_loopback_client(me, false)?, None, 200_000)
        }
        Source::App { exe } => {
            let pid = super::procs::find_root(exe).ok_or_else(|| format!("{exe} is not running"))?;
            (AudioClient::new_application_loopback_client(pid, true)?, Some(pid), 200_000)
        }
    };
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: buffer };
    client.initialize_client(&fmt, Direction::Capture, mode, None)?;
    Ok(OpenedInput { client, app_pid })
}

fn input_thread(input: Input, mut writers: Vec<RouteWriter>, level: Arc<Level>, stop: Arc<AtomicBool>, t0: Instant) {
    let _ = initialize_mta();
    boost_thread();
    let mut last_err = String::new();
    log::info!("Input '{}': opening {:?}", input.name, input.source);
    let what = format!("input '{}'", input.name);
    while !stop.load(Ordering::Relaxed) {
        // A muted input lets go of its device, so a Bluetooth headset can
        // leave call mode and other apps get the mic to themselves.
        if level.is_muted() {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        if !guarded(&what, || input_once(&input, &mut writers, &level, &stop, t0, &mut last_err)) {
            last_err.clear();
        }
        // Just muted: go straight back to waiting for unmute.
        if level.is_muted() {
            continue;
        }
        sleep_unless_stopped(&stop, RETRY);
    }
}

/// One try at opening an input and running it until it stops.
fn input_once(
    input: &Input,
    writers: &mut [RouteWriter],
    level: &Level,
    stop: &AtomicBool,
    t0: Instant,
    last_err: &mut String,
) {
    match timed(&format!("input '{}'", input.name), || open_input(input)) {
        Ok(opened) => {
            last_err.clear();
            log::info!("Input '{}' running ({} ms after launch)", input.name, t0.elapsed().as_millis());
            match run_input(&opened, writers, level, stop) {
                Err(e) => log::warn!("Input '{}' stopped: {e}; reopening", input.name),
                Ok(()) if level.is_muted() => log::info!("Input '{}' muted, device released", input.name),
                Ok(()) => {}
            }
            let _ = opened.client.stop_stream();
        }
        Err(e) => {
            let msg = e.to_string();
            if msg != *last_err {
                log::warn!("Input '{}' not ready: {msg}; will keep trying", input.name);
                *last_err = msg;
            }
        }
    }
}

fn run_input(opened: &OpenedInput, writers: &mut [RouteWriter], level: &Level, stop: &AtomicBool) -> Res<()> {
    let client = &opened.client;
    let event = client.set_get_eventhandle()?;
    let capture = client.get_audiocaptureclient()?;
    client.start_stream()?;
    let block = (CHANNELS * 4) as usize;
    let mut bytes = vec![0u8; RATE as usize * block]; // one second, more than any packet
    let mut floats: Vec<f32> = Vec::with_capacity(RATE as usize * CHANNELS);
    let mut stereo: Vec<f32> = Vec::with_capacity(RATE as usize * CHANNELS);
    let mut last_check = Instant::now();
    while !stop.load(Ordering::Relaxed) && !level.is_muted() {
        // Loopback streams send no events while nothing plays, so don't treat
        // a timeout as an error.
        let _ = event.wait_for_event(10);
        loop {
            let frames = capture.get_next_packet_size()?.unwrap_or(0) as usize;
            if frames == 0 {
                break;
            }
            let (got, _info) = capture.read_from_device(&mut bytes[..frames.max(1) * block])?;
            let got = got as usize;
            floats.clear();
            floats.extend(
                bytes[..got * block]
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            );
            dsp::to_stereo(&floats, CHANNELS, level.gain(), &mut stereo);
            for w in writers.iter_mut() {
                w.push(&stereo);
            }
        }
        if let Some(pid) = opened.app_pid {
            if last_check.elapsed() > Duration::from_secs(2) {
                last_check = Instant::now();
                if !super::procs::is_alive(pid) {
                    return Err("the app closed".into());
                }
            }
        }
    }
    Ok(())
}

// ---------- outputs ----------

fn open_output(output: &Output) -> Res<(AudioClient, NameMatch)> {
    let (mut client, fit) = device_client(Direction::Render, &output.device)?;
    let (_, min_period) = client.get_device_period().unwrap_or((100_000, 30_000));
    let buffer = (min_period * 3).max(100_000); // at least 10 ms
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: buffer };
    client.initialize_client(&format(), Direction::Render, mode, None)?;
    Ok((client, fit))
}

fn output_thread(
    output: Output,
    mut readers: Vec<Feed>,
    level: Arc<Level>,
    master_mute: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    t0: Instant,
) {
    let _ = initialize_mta();
    boost_thread();
    let mut last_err = String::new();
    log::info!("Output '{}': opening '{}'", output.name, output.device);
    let what = format!("output '{}'", output.name);
    while !stop.load(Ordering::Relaxed) {
        if !guarded(&what, || {
            output_once(&output, &mut readers, &level, &master_mute, &stop, t0, &mut last_err)
        }) {
            last_err.clear();
        }
        sleep_unless_stopped(&stop, RETRY);
    }
}

/// One try at opening an output and playing to it until it stops.
fn output_once(
    output: &Output,
    readers: &mut [Feed],
    level: &Level,
    master_mute: &AtomicBool,
    stop: &AtomicBool,
    t0: Instant,
    last_err: &mut String,
) {
    match timed(&format!("output '{}'", output.name), || open_output(output)) {
        Ok((client, fit)) => {
            last_err.clear();
            log::info!("Output '{}' running ({} ms after launch)", output.name, t0.elapsed().as_millis());
            // Playing on a stand-in: move over once the real device turns up.
            let recheck = (fit == NameMatch::Loose).then_some(output.device.as_str());
            if let Err(e) = run_output(&client, readers, level, master_mute, stop, recheck) {
                log::warn!("Output '{}' stopped: {e}; reopening", output.name);
            }
            let _ = client.stop_stream();
        }
        Err(e) => {
            let msg = e.to_string();
            if msg != *last_err {
                log::warn!(
                    "Output '{}' not ready: {msg}; it starts by itself once the device is there",
                    output.name
                );
                *last_err = msg;
            }
            // Keep draining so inputs don't pile up stale sound meanwhile.
            let mut scratch = vec![0.0f32; 4800 * CHANNELS];
            for r in readers.iter_mut() {
                r.reader.mix_into(&mut scratch, 0.0);
            }
        }
    }
}

fn run_output(
    client: &AudioClient,
    readers: &mut [Feed],
    level: &Level,
    master_mute: &AtomicBool,
    stop: &AtomicBool,
    recheck: Option<&str>,
) -> Res<()> {
    let event = client.set_get_eventhandle()?;
    let render = client.get_audiorenderclient()?;
    let mut last_check = Instant::now();
    let mut mix: Vec<f32> = Vec::with_capacity(RATE as usize * CHANNELS);
    let mut bytes: Vec<u8> = Vec::with_capacity(RATE as usize * CHANNELS * 4);
    // Start with one buffer of silence so the first event has room to fill.
    let first = client.get_available_space_in_frames()? as usize;
    render.write_to_device(&vec![0u8; first * CHANNELS * 4], None)?;
    client.start_stream()?;
    while !stop.load(Ordering::Relaxed) {
        if event.wait_for_event(1000).is_err() {
            // The device may have been unplugged or changed format.
            return Err("no events from the device".into());
        }
        if let Some(name) = recheck {
            if last_check.elapsed() > Duration::from_secs(2) {
                last_check = Instant::now();
                if best_match_now(Direction::Render, name).is_some_and(|m| m > NameMatch::Loose) {
                    return Err(format!("'{name}' is connected now; moving to it").into());
                }
            }
        }
        let frames = client.get_available_space_in_frames()? as usize;
        if frames == 0 {
            continue;
        }
        mix.clear();
        mix.resize(frames * CHANNELS, 0.0);
        for r in readers.iter_mut() {
            r.mix_into(&mut mix);
        }
        let gain = if master_mute.load(Ordering::Relaxed) { 0.0 } else { level.gain() };
        dsp::finish(&mut mix, gain);
        bytes.clear();
        for s in &mix {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        render.write_to_device(&bytes, None)?;
    }
    Ok(())
}
