//! Platform-free audio plumbing: shared gain controls and the per-route ring
//! buffer with drift correction. Every stream runs at 48 kHz stereo f32
//! (Windows converts device formats for us), but two devices never run at
//! exactly the same speed, so each route slowly speeds up or slows down its
//! reading to keep its buffer near the target fill.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;

/// Gain and mute for one strip, shared between the audio threads and the
/// config watcher. Changing it never restarts a stream.
pub struct Level {
    gain_bits: AtomicU32,
    mute: AtomicBool,
}

impl Level {
    pub fn new(gain_db: f32, mute: bool) -> Self {
        let l = Level { gain_bits: AtomicU32::new(0), mute: AtomicBool::new(mute) };
        l.set(gain_db, mute);
        l
    }

    pub fn set(&self, gain_db: f32, mute: bool) {
        self.gain_bits
            .store(crate::config::db_to_gain(gain_db).to_bits(), Ordering::Relaxed);
        self.mute.store(mute, Ordering::Relaxed);
    }

    pub fn is_muted(&self) -> bool {
        self.mute.load(Ordering::Relaxed)
    }

    /// Linear gain, 0 when muted.
    pub fn gain(&self) -> f32 {
        if self.mute.load(Ordering::Relaxed) {
            0.0
        } else {
            f32::from_bits(self.gain_bits.load(Ordering::Relaxed))
        }
    }
}

/// Builds one route: the writer goes to the input thread, the reader to the
/// output thread.
pub fn route(latency_ms: u32) -> (RouteWriter, RouteReader) {
    let target = (RATE as usize * latency_ms.clamp(5, 500) as usize / 1000).max(64);
    // Room for a full second, so a stalled reader never blocks a writer.
    let (prod, cons) = rtrb::RingBuffer::new(RATE as usize * CHANNELS);
    (
        RouteWriter { prod },
        RouteReader {
            cons,
            target,
            primed: false,
            pos: 0.0,
            prev: [0.0; 2],
            cur: [0.0; 2],
            fill_avg: target as f64,
            underruns: 0,
        },
    )
}

pub struct RouteWriter {
    prod: rtrb::Producer<f32>,
}

impl RouteWriter {
    /// Pushes interleaved stereo samples. If the reader has stopped (output
    /// unplugged), the chunk is dropped rather than blocking the input.
    pub fn push(&mut self, samples: &[f32]) {
        if self.prod.slots() < samples.len() {
            return;
        }
        if let Ok(mut chunk) = self.prod.write_chunk_uninit(samples.len()) {
            let (a, b) = chunk.as_mut_slices();
            for (d, s) in a.iter_mut().chain(b.iter_mut()).zip(samples) {
                d.write(*s);
            }
            unsafe { chunk.commit_all() };
        }
    }
}

pub struct RouteReader {
    cons: rtrb::Consumer<f32>,
    target: usize,
    primed: bool,
    pos: f64,
    prev: [f32; 2],
    cur: [f32; 2],
    fill_avg: f64,
    pub underruns: u64,
}

impl RouteReader {
    fn avail_frames(&self) -> usize {
        self.cons.slots() / CHANNELS
    }

    fn pop_frame(&mut self) -> Option<[f32; 2]> {
        if self.cons.slots() < 2 {
            return None;
        }
        let l = self.cons.pop().ok()?;
        let r = self.cons.pop().ok()?;
        Some([l, r])
    }

    fn skip_frames(&mut self, n: usize) {
        if let Ok(chunk) = self.cons.read_chunk(n * CHANNELS) {
            chunk.commit_all();
        }
    }

    /// Adds this route's sound, times `gain`, into `out` (interleaved stereo).
    pub fn mix_into(&mut self, out: &mut [f32], gain: f32) {
        let frames = out.len() / CHANNELS;
        let avail = self.avail_frames();

        if !self.primed {
            // Wait until the buffer holds the target amount before playing, so
            // short gaps between capture packets don't crackle.
            if avail < self.target + 2 {
                return;
            }
            self.prev = self.pop_frame().unwrap();
            self.cur = self.pop_frame().unwrap();
            self.pos = 0.0;
            self.fill_avg = self.target as f64;
            self.primed = true;
        } else if avail > self.target * 4 + frames {
            // Far too much queued up (e.g. the output stalled): drop the excess
            // instead of carrying the delay around forever.
            self.skip_frames(avail - self.target);
        }

        let avail = self.avail_frames() as f64;
        self.fill_avg = self.fill_avg * 0.98 + avail * 0.02;
        let err = (self.fill_avg - self.target as f64) / self.target as f64;
        // At most 0.5% faster or slower: inaudible, and far more than any real
        // clock difference between two sound cards.
        let step = 1.0 + (err * 0.005).clamp(-0.005, 0.005);

        for frame in out.chunks_exact_mut(CHANNELS) {
            while self.pos >= 1.0 {
                match self.pop_frame() {
                    Some(f) => {
                        self.prev = self.cur;
                        self.cur = f;
                        self.pos -= 1.0;
                    }
                    None => {
                        // Ran dry: go quiet and wait for the buffer to refill.
                        self.primed = false;
                        self.underruns += 1;
                        return;
                    }
                }
            }
            let t = self.pos as f32;
            frame[0] += (self.prev[0] + (self.cur[0] - self.prev[0]) * t) * gain;
            frame[1] += (self.prev[1] + (self.cur[1] - self.prev[1]) * t) * gain;
            self.pos += step;
        }
    }
}

/// Converts `channels`-channel interleaved samples to stereo, applying `gain`.
/// Mono is copied to both sides; extra channels beyond the first two are dropped.
pub fn to_stereo(input: &[f32], channels: usize, gain: f32, out: &mut Vec<f32>) {
    out.clear();
    match channels {
        0 => {}
        1 => {
            for s in input {
                out.push(s * gain);
                out.push(s * gain);
            }
        }
        _ => {
            for f in input.chunks_exact(channels) {
                out.push(f[0] * gain);
                out.push(f[1] * gain);
            }
        }
    }
}

/// Final stage for an output: gain, and a soft limit so a loud sum never clips harshly.
pub fn finish(buf: &mut [f32], gain: f32) {
    for s in buf {
        let v = *s * gain;
        *s = if v.abs() <= 0.9 {
            v
        } else {
            // Smoothly bend everything above 0.9 so it never passes 1.0.
            let sign = v.signum();
            let over = v.abs() - 0.9;
            sign * (0.9 + 0.1 * (over / (over + 0.1)))
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(n: usize, start: usize) -> Vec<f32> {
        (start..start + n)
            .flat_map(|i| {
                let v = (i as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin() * 0.5;
                [v, v]
            })
            .collect()
    }

    #[test]
    fn plays_after_priming_and_keeps_level() {
        let (mut w, mut r) = route(10); // 480 frames target
        let mut out = vec![0.0; 480 * 2];
        r.mix_into(&mut out, 1.0);
        assert!(out.iter().all(|s| *s == 0.0), "silent before primed");
        let mut t = 0;
        for _ in 0..200 {
            w.push(&sine(480, t));
            t += 480;
            out.iter_mut().for_each(|s| *s = 0.0);
            r.mix_into(&mut out, 1.0);
        }
        let peak = out.iter().fold(0f32, |a, s| a.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.02, "peak {peak}");
        assert_eq!(r.underruns, 0);
    }

    #[test]
    fn corrects_clock_drift() {
        // Writer runs 0.2% fast (a big real-world difference). Without
        // correction the buffer would grow by ~2 frames every block.
        let (mut w, mut r) = route(20);
        let mut out = vec![0.0; 480 * 2];
        let mut t = 0;
        let mut debt = 0.0f64;
        for _ in 0..3000 {
            debt += 480.0 * 1.002;
            let n = debt as usize;
            debt -= n as f64;
            w.push(&sine(n, t));
            t += n;
            out.iter_mut().for_each(|s| *s = 0.0);
            r.mix_into(&mut out, 1.0);
        }
        let fill = r.avail_frames();
        assert!(fill < r.target * 2, "fill {fill} target {}", r.target);
        assert_eq!(r.underruns, 0);
    }

    #[test]
    fn underrun_goes_quiet_then_recovers() {
        let (mut w, mut r) = route(10);
        w.push(&sine(600, 0));
        let mut out = vec![0.0; 480 * 2];
        r.mix_into(&mut out, 1.0);
        out.iter_mut().for_each(|s| *s = 0.0);
        r.mix_into(&mut out, 1.0); // runs dry
        assert_eq!(r.underruns, 1);
        w.push(&sine(1000, 600));
        out.iter_mut().for_each(|s| *s = 0.0);
        r.mix_into(&mut out, 1.0);
        assert!(out.iter().any(|s| *s != 0.0));
    }

    #[test]
    fn stereo_conversion_and_limit() {
        let mut v = Vec::new();
        to_stereo(&[0.1, 0.2], 1, 2.0, &mut v);
        assert_eq!(v, vec![0.2, 0.2, 0.4, 0.4]);
        to_stereo(&[0.1, 0.2, 0.3, 0.4, 0.5, 0.6], 3, 1.0, &mut v);
        assert_eq!(v, vec![0.1, 0.2, 0.4, 0.5]);
        let mut b = [5.0, -5.0, 0.5];
        finish(&mut b, 1.0);
        assert!(b[0] < 1.0 && b[0] > 0.9 && b[1] > -1.0 && b[2] == 0.5);
    }

    #[test]
    fn level_mute() {
        let l = Level::new(0.0, false);
        assert!((l.gain() - 1.0).abs() < 1e-6);
        l.set(0.0, true);
        assert_eq!(l.gain(), 0.0);
    }
}
