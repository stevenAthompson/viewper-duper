use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use std::{collections::VecDeque, sync::Arc, time::{Duration, Instant}};

/// Samples waiting for the sound card, and the clock they drive.
pub(crate) struct Ring {
    samples: VecDeque<f32>,
    /// Media time just after the newest sample.
    end: f64,
    pub speed: f64,
    pub volume: f32,
    pub muted: bool,
    pub paused: bool,
    /// The file has no more sound. The clock then runs on without it.
    pub ended: bool,
    /// Media time `at.0` is heard at the moment `at.1`.
    at: (f64, Instant),
    running: bool,
}

pub(crate) struct Output { pub ring: Arc<Mutex<Ring>>, pub channels: u16, pub rate: u32, _stream: cpal::Stream }

impl Output {
    pub fn open() -> Option<Self> {
        let device = cpal::default_host().default_output_device()?;
        let config = device.default_output_config().ok()?.config();
        let (channels, rate) = (config.channels, config.sample_rate);
        let ring = Arc::new(Mutex::new(Ring { samples: VecDeque::new(), end: 0.0, speed: 1.0, volume: 1.0, muted: false, paused: true, ended: false, at: (0.0, Instant::now()), running: false }));
        let r = ring.clone();
        let stream = device.build_output_stream::<f32, _, _>(config, move |out, info| {
            let t = info.timestamp();
            let latency = t.playback.duration_since(t.callback);
            r.lock().fill(out, channels as usize, rate, latency);
        }, |_| {}, None).ok()?;
        stream.play().ok()?;
        Some(Self { ring, channels, rate, _stream: stream })
    }
}

impl Ring {
    fn fill(&mut self, out: &mut [f32], channels: usize, rate: u32, latency: Duration) {
        out.fill(0.0);
        if self.paused { self.running = false; return }
        let have = self.samples.len().min(out.len());
        let start = self.end - self.queued(channels, rate);
        if have < out.len() && !self.ended {
            // Too little data. Hold the clock instead of letting the picture run ahead.
            if have == 0 { self.running = false; self.at.0 = start; return }
        }
        let gain = if self.muted { 0.0 } else { self.volume * self.volume };
        for (o, s) in out.iter_mut().zip(self.samples.drain(..have)) { *o = s * gain }
        if have < out.len() && self.ended { self.end += (out.len() - have) as f64 / channels as f64 / rate as f64 * self.speed }
        let heard = Instant::now() + latency;
        // Windows asks for sound a little early or late each time. Following that at once would make the picture stutter, so small differences are worked in slowly.
        let guess = self.clock(heard);
        let smooth = self.running && (start - guess).abs() < 0.04 * self.speed;
        self.at = (if smooth { guess + (start - guess) * 0.05 } else { start }, heard);
        self.running = true;
    }
    fn queued(&self, channels: usize, rate: u32) -> f64 { self.samples.len() as f64 / channels as f64 / rate as f64 * self.speed }
    pub fn seconds(&self, channels: u16, rate: u32) -> f64 { self.samples.len() as f64 / channels as f64 / rate as f64 }

    pub fn end_time(&self) -> f64 { self.end }
    pub fn push(&mut self, data: &[f32], end: f64) { self.samples.extend(data); self.end = end }
    pub fn clear(&mut self, at: f64) { self.samples.clear(); self.end = at; self.at = (at, Instant::now()); self.running = false; self.ended = false }

    /// The media time being heard now.
    pub fn clock(&self, now: Instant) -> f64 {
        if !self.running { return self.at.0 }
        let d = if now >= self.at.1 { (now - self.at.1).as_secs_f64() } else { -(self.at.1 - now).as_secs_f64() };
        // A callback that is late by more than this means the device stopped.
        self.at.0 + d.min(0.25) * self.speed
    }
}

/// Changes speed without changing pitch, by overlapping short pieces of sound where they fit best (WSOLA).
pub(crate) struct Stretch { channels: usize, piece: usize, overlap: usize, search: usize, input: Vec<f32>, tail: Vec<f32>, at: f64 }
impl Stretch {
    pub fn new(channels: usize, rate: u32) -> Self {
        let ms = |m: usize| rate as usize * m / 1000;
        Self { channels, piece: ms(60), overlap: ms(12), search: ms(12), input: Vec::new(), tail: Vec::new(), at: 0.0 }
    }
    pub fn reset(&mut self) { self.input.clear(); self.tail.clear(); self.at = 0.0 }
    pub fn run(&mut self, data: &[f32], speed: f64, out: &mut Vec<f32>) {
        let ch = self.channels;
        self.input.extend_from_slice(data);
        let step = self.piece - self.overlap;
        while (self.at as usize + self.search + self.piece) * ch <= self.input.len() {
            let base = self.at as usize;
            let mut best = (f32::MIN, 0);
            if !self.tail.is_empty() {
                for o in (0..self.search).step_by(4) {
                    let s = &self.input[(base + o) * ch..];
                    let (mut dot, mut energy) = (0.0f32, 1e-6f32);
                    for i in (0..self.overlap * ch).step_by(ch * 4) { dot += s[i] * self.tail[i]; energy += s[i] * s[i] }
                    let score = dot / energy.sqrt();
                    if score > best.0 { best = (score, o) }
                }
            }
            let s = &self.input[(base + best.1) * ch..][..self.piece * ch];
            for f in 0..self.overlap {
                let k = f as f32 / self.overlap as f32;
                for c in 0..ch { let i = f * ch + c; out.push(if self.tail.is_empty() { s[i] } else { self.tail[i] * (1.0 - k) + s[i] * k }) }
            }
            out.extend_from_slice(&s[self.overlap * ch..step * ch]);
            self.tail.clear();
            self.tail.extend_from_slice(&s[step * ch..]);
            self.at += step as f64 * speed;
            // At high speed the next piece can start past the end of what is here.
            if self.at as usize > 48000 { let cut = (self.at as usize).min(self.input.len() / ch); self.input.drain(..cut * ch); self.at -= cut as f64 }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stretch_changes_length_but_not_pitch() {
        let rate = 48000;
        let tone: Vec<f32> = (0..rate * 2).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin()).collect();
        for speed in [0.5, 1.5, 2.0] {
            let mut out = Vec::new();
            let mut s = Stretch::new(1, rate as u32);
            for c in tone.chunks(1024) { s.run(c, speed, &mut out) }
            let want = tone.len() as f64 / speed;
            assert!((out.len() as f64 / want - 1.0).abs() < 0.1, "{speed}: {} vs {want}", out.len());
            let crossings = out.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f64;
            let hz = crossings / (out.len() as f64 / rate as f64);
            assert!((hz - 440.0).abs() < 12.0, "{speed}: {hz} Hz");
        }
    }
}
