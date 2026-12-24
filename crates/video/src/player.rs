use crate::{AvCodec, AvFrame, AvPacket, AvBuffer, ColorInfo, Cue, Error, Info, Result, Sws, Swr, audio, check, ff, input::{Input, share_device}, subs};
use parking_lot::{Condvar, Mutex, MutexGuard};
use std::{collections::VecDeque, ffi::c_void, fs::File, ptr, sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};
use windows::{Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Fence, ID3D12Resource}, core::Interface};

/// Decoded frames kept ready. The hardware pool in `input.rs` must be larger than this.
const READY: usize = 6;
const QUEUE_BYTES: usize = 48 << 20;
const QUEUE_PACKETS: usize = 48;

#[derive(Clone, Default)]
pub struct Options {
    pub device: Option<ID3D12Device>,
    pub muted: bool, pub volume: f32, pub paused: bool, pub repeat: bool,
    /// Start here instead of at the beginning.
    pub start: f64,
    /// Stream numbers from `Info`. `None` takes the file's default sound and no subtitles.
    pub audio_track: Option<usize>, pub subtitle_track: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State { Playing, Paused, Ended }

/// A decoder texture on the shared GPU device.
pub struct GpuFrame(pub(crate) AvFrame);

pub enum FrameData {
    /// The decoder's own texture. Wait for the fence before reading it, and keep the `Frame` until the GPU is done.
    Gpu(GpuFrame),
    /// NV12 rows without gaps, or P010 when `ten_bit`.
    Planes { y: Vec<u8>, uv: Vec<u8>, ten_bit: bool },
    Rgba(Vec<u8>),
}
pub struct Frame { pub pts: f64, pub width: u32, pub height: u32, pub color: ColorInfo, pub data: FrameData, serial: u64 }
impl Frame {
    /// Texture, array slice, fence and the fence value that means "ready".
    pub fn gpu(&self) -> Option<(ID3D12Resource, u32, ID3D12Fence, u64)> {
        let FrameData::Gpu(f) = &self.data else { return None };
        unsafe {
            let d = &*((*f.0.0).data[0] as *const ff::AVD3D12VAFrame);
            let texture = ID3D12Resource::from_raw_borrowed(&(d.texture as *mut c_void))?.clone();
            let fence = ID3D12Fence::from_raw_borrowed(&(d.sync_ctx.fence as *mut c_void))?.clone();
            Some((texture, d.subresource_index as u32, fence, d.sync_ctx.fence_value))
        }
    }
}

enum Msg { Packet(AvPacket), Flush { serial: u64, from: f64 }, End }
#[derive(Clone, Copy)]
struct Seek { serial: u64, to: f64, exact: bool }
#[derive(Clone, Copy, PartialEq)]
enum Sound { Opening, None, On }

struct Core {
    video: VecDeque<Msg>, audio: VecDeque<Msg>, bytes: usize,
    frames: VecDeque<Frame>,
    serial: u64,
    seek: Option<Seek>,
    video_done: bool,
    audio_track: Option<usize>, sub_track: Option<usize>,
    sound: Sound,
    ring: Option<(Arc<Mutex<audio::Ring>>, u16, u32)>,
    speed: f64, volume: f32, muted: bool, repeat: bool,
    paused: bool,
    /// After opening or seeking, time stands still until the first picture is ready.
    holding: bool,
    stepped: bool,
    /// Clock for files without sound.
    wall: (f64, Instant),
    cues: Vec<Cue>,
    hardware: bool,
    error: Option<String>,
    dropped: u64, shown: u64, late: u64, last_shown: Option<Instant>,
}
struct Shared { core: Mutex<Core>, wake: Condvar, stop: Arc<AtomicBool>, threads: Mutex<usize>, ended: Condvar }
impl Shared {
    fn stopped(&self) -> bool { self.stop.load(Ordering::Relaxed) }
    fn wait<'a>(&'a self, core: &mut MutexGuard<'a, Core>) { self.wake.wait(core) }
}
impl Core {
    fn running(&self) -> bool { !self.paused && !self.holding }
    fn apply(&mut self) {
        let run = self.running();
        if let Some((r, ..)) = &self.ring { let mut r = r.lock(); r.paused = !run; r.speed = self.speed; r.volume = self.volume; r.muted = self.muted }
    }
    fn clock(&self, now: Instant) -> f64 {
        if let (Sound::On, Some((r, ..))) = (self.sound, &self.ring) { return r.lock().clock(now) }
        if self.running() { self.wall.0 + now.saturating_duration_since(self.wall.1).as_secs_f64() * self.speed } else { self.wall.0 }
    }
    fn set_clock(&mut self, t: f64) {
        self.wall = (t, Instant::now());
        if let Some((r, ..)) = &self.ring { r.lock().clear(t) }
    }
    fn start_seek(&mut self, to: f64, exact: bool) {
        self.serial += 1;
        self.seek = Some(Seek { serial: self.serial, to, exact });
        self.frames.clear();
        self.video.clear();
        self.audio.clear();
        self.bytes = 0;
        self.video_done = false;
        self.holding = true;
        self.set_clock(to);
        self.apply();
    }
}

pub struct Player { shared: Arc<Shared>, info: Info, current: Option<Arc<Frame>> }

impl Player {
    /// Reads the file header, so call this away from the UI thread.
    pub fn open(file: File, o: Options) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let input = Input::open(file, stop.clone())?;
        let info = input.info()?;
        let pick = |t: &[crate::Track]| t.iter().find(|t| t.default).or(t.first()).map(|t| t.stream);
        let audio_track = o.audio_track.filter(|t| info.audio.iter().any(|a| a.stream == *t)).or_else(|| pick(&info.audio));
        let gpu = o.device.as_ref().and_then(|d| share_device(d).ok());
        let core = Core {
            video: VecDeque::new(), audio: VecDeque::new(), bytes: 0, frames: VecDeque::new(), serial: 0, seek: None, video_done: false,
            audio_track, sub_track: o.subtitle_track, sound: if audio_track.is_some() { Sound::Opening } else { Sound::None }, ring: None,
            speed: 1.0, volume: o.volume, muted: o.muted, repeat: o.repeat, paused: o.paused, holding: true, stepped: false, wall: (0.0, Instant::now()),
            cues: Vec::new(), hardware: false, error: None, dropped: 0, shown: 0, late: 0, last_shown: None,
        };
        let shared = Arc::new(Shared { core: Mutex::new(core), wake: Condvar::new(), stop, threads: Mutex::new(0), ended: Condvar::new() });
        let video = VideoThread::new(&input, &info, gpu, shared.clone())?;
        let (start, bases) = (input.start(), Bases::new(&input));
        let count = shared.clone();
        let spawn = move |name: &str, f: Box<dyn FnOnce() + Send>| {
            struct Ended(Arc<Shared>);
            impl Drop for Ended { fn drop(&mut self) { *self.0.threads.lock() -= 1; self.0.ended.notify_all(); } }
            *count.threads.lock() += 1;
            let mark = Ended(count.clone());
            std::thread::Builder::new().name(name.into()).spawn(move || { let _mark = mark; f() }).map_err(|e| Error(e.to_string()))
        };
        spawn("video-decode", Box::new(move || video.run()))?;
        if let Some(track) = audio_track {
            let (c, _) = match input.decoder(track, None, 1) { Ok(c) => c, Err(_) => { shared.core.lock().sound = Sound::None; return Self::start(shared, info, input, start, bases, &spawn) } };
            let s = shared.clone();
            let base = bases.0[track];
            spawn("audio-decode", Box::new(move || run_audio(c, base, start, s)))?;
        }
        if o.start > 0.0 { shared.core.lock().start_seek(o.start, true) }
        Self::start(shared, info, input, start, bases, &spawn)
    }

    fn start(shared: Arc<Shared>, info: Info, input: Input, start: f64, bases: Bases, spawn: &dyn Fn(&str, Box<dyn FnOnce() + Send>) -> Result<std::thread::JoinHandle<()>>) -> Result<Self> {
        let (s, video) = (shared.clone(), info.video);
        spawn("demux", Box::new(move || run_demux(input, video, start, bases, s)))?;
        Ok(Self { shared, info, current: None })
    }

    pub fn info(&self) -> &Info { &self.info }
    pub fn error(&self) -> Option<String> { self.shared.core.lock().error.clone() }
    pub fn hardware(&self) -> bool { self.shared.core.lock().hardware }
    /// Frames shown, frames skipped, and frames that stayed on screen for more than 1.6 times as long as they should.
    pub fn counts(&self) -> (u64, u64, u64) { let c = self.shared.core.lock(); (c.shown, c.dropped, c.late) }
    pub fn has_sound(&self) -> bool { self.shared.core.lock().sound != Sound::None }

    pub fn state(&self) -> State {
        let c = self.shared.core.lock();
        if c.paused { if self.at_end(&c) { State::Ended } else { State::Paused } } else { State::Playing }
    }
    fn at_end(&self, c: &Core) -> bool { c.video_done && c.frames.is_empty() && !c.holding }

    pub fn position(&self) -> f64 {
        let c = self.shared.core.lock();
        let t = if c.paused && let Some(f) = &self.current && f.serial == c.serial { f.pts } else { c.clock(Instant::now()) };
        t.clamp(0.0, self.info.duration.max(0.0))
    }

    /// The picture for this moment. Late frames are skipped.
    pub fn frame(&mut self) -> Option<Arc<Frame>> {
        let now = Instant::now();
        let mut c = self.shared.core.lock();
        let fresh = self.current.as_ref().is_none_or(|f| f.serial != c.serial);
        if fresh {
            if c.sound != Sound::Opening && let Some(f) = c.frames.pop_front() {
                if c.holding {
                    c.holding = false;
                    if c.sound != Sound::On || c.paused { c.wall = (f.pts, now) } else { c.wall.1 = now }
                    c.apply();
                }
                c.shown += 1;
                c.last_shown = None;
                self.current = Some(Arc::new(f));
                self.shared.wake.notify_all();
            }
        } else if c.running() {
            let clock = c.clock(now) + 0.004;
            let mut newest: Option<Frame> = None;
            while let Some(next) = c.frames.front().map(|f| f.pts) && next <= clock {
                if let Some(f) = &newest {
                    // Two frames can be due at once just because the screen and the video are slightly out of step. Skip one only when really behind.
                    if clock - f.pts < 1.5 * (next - f.pts) { break }
                    c.dropped += 1;
                }
                newest = c.frames.pop_front();
            }
            if let Some(f) = newest {
                let usual = self.current.as_ref().map_or(0.0, |o| f.pts - o.pts) / c.speed;
                if c.last_shown.replace(now).is_some_and(|t| (now - t).as_secs_f64() > 1.6 * usual) { c.late += 1 }
                c.shown += 1;
                self.current = Some(Arc::new(f));
                self.shared.wake.notify_all();
            } else if self.at_end(&c) {
                let last = self.current.as_ref().map_or(0.0, |f| f.pts) + 1.0 / self.info.fps.max(1.0);
                if clock >= last {
                    if c.repeat { c.start_seek(0.0, false) } else { c.paused = true; c.apply() }
                    self.shared.wake.notify_all();
                }
            }
        }
        self.current.clone()
    }

    /// How long until `frame` may return something new. `None` while nothing moves.
    pub fn next_change(&self) -> Option<Duration> {
        let c = self.shared.core.lock();
        if c.error.is_some() { return None }
        if c.holding || self.current.as_ref().is_none_or(|f| f.serial != c.serial) { return Some(Duration::from_millis(4)) }
        if c.paused { return None }
        let wait = c.frames.front().map_or(0.004, |f| (f.pts - c.clock(Instant::now())) / c.speed);
        Some(Duration::from_secs_f64(wait.clamp(0.0, 0.25)))
    }

    fn with(&self, f: impl FnOnce(&mut Core)) { let mut c = self.shared.core.lock(); f(&mut c); c.apply(); self.shared.wake.notify_all(); }

    pub fn play(&self) {
        let ended = self.state() == State::Ended;
        let at = self.current.as_ref().map(|f| f.pts);
        self.with(|c| {
            c.paused = false;
            if ended { c.start_seek(0.0, false) }
            // Stepping moved the picture but not the sound, so line them up again.
            else if std::mem::take(&mut c.stepped) { c.start_seek(at.unwrap_or(0.0), true) }
            else { c.wall.1 = Instant::now() }
        })
    }
    pub fn pause(&self) { self.with(|c| { let t = c.clock(Instant::now()); c.wall = (t, Instant::now()); c.paused = true }) }
    pub fn toggle(&self) { if self.state() == State::Playing { self.pause() } else { self.play() } }
    /// `exact` stops at the right frame. Otherwise the nearest earlier key frame is used, which is faster.
    pub fn seek(&self, to: f64, exact: bool) { let to = to.clamp(0.0, (self.info.duration - 0.05).max(0.0)); self.with(|c| { c.stepped = false; c.start_seek(to, exact) }) }
    pub fn step(&mut self, forward: bool) {
        let step = 1.0 / if self.info.fps > 0.0 { self.info.fps } else { 25.0 };
        let Some((cur, serial)) = self.current.as_ref().map(|f| (f.pts, f.serial)) else { return };
        let mut c = self.shared.core.lock();
        // Aim a little before the frame, because its time may be rounded. A second step back can come before the first one is done.
        let back = if serial == c.serial { cur - step * 1.25 } else { c.clock(Instant::now()) - step };
        c.paused = true;
        c.stepped = true;
        if forward {
            if let Some(f) = c.frames.pop_front() { c.wall = (f.pts, Instant::now()); c.shown += 1; self.current = Some(Arc::new(f)) }
        } else if cur > 0.0 { c.start_seek(back.max(0.0), true) }
        c.apply();
        self.shared.wake.notify_all();
    }
    pub fn set_volume(&self, volume: f32, muted: bool) { self.with(|c| { c.volume = volume; c.muted = muted }) }
    pub fn set_repeat(&self, on: bool) { self.with(|c| c.repeat = on) }
    pub fn speed(&self) -> f64 { self.shared.core.lock().speed }
    pub fn set_speed(&self, speed: f64) { let at = self.position(); self.with(|c| { c.speed = speed.clamp(0.25, 4.0); c.start_seek(at, true) }) }
    pub fn audio_track(&self) -> Option<usize> { self.shared.core.lock().audio_track }
    pub fn subtitle_track(&self) -> Option<usize> { self.shared.core.lock().sub_track }
    pub fn set_subtitle_track(&self, stream: Option<usize>) { let at = self.position(); self.with(|c| { c.sub_track = stream; c.cues.clear(); if stream.is_some() { c.start_seek(at, true) } }) }
    pub fn cues(&self) -> Vec<Cue> { let c = self.shared.core.lock(); let t = c.clock(Instant::now()); c.cues.iter().filter(|q| q.start <= t && t < q.end).cloned().collect() }
}
/// Waits for a player that is being dropped to let go of the GPU.
pub struct Closing(Arc<Shared>);
impl Closing {
    pub fn done(&self) -> bool { *self.0.threads.lock() == 0 }
    /// Returns false if it takes longer than `limit`, for example because a network share does not answer.
    pub fn wait(self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        let mut n = self.0.threads.lock();
        while *n > 0 { if self.0.ended.wait_until(&mut n, until).timed_out() { return *n == 0 } }
        true
    }
}
impl Player {
    /// Stops playback. The app must wait for this before it exits.
    pub fn close(self) -> Closing { Closing(self.shared.clone()) }
}
impl Drop for Player {
    fn drop(&mut self) {
        // The threads end by themselves. A slow network share must not hold up the window.
        self.shared.stop.store(true, Ordering::Relaxed);
        let c = self.shared.core.lock();
        if let Some((r, ..)) = &c.ring { r.lock().paused = true }
        self.shared.wake.notify_all();
    }
}

/// Seconds per timestamp unit, for each stream.
struct Bases(Vec<f64>);
impl Bases { fn new(i: &Input) -> Self { Self((0..unsafe { (*i.ctx).nb_streams } as usize).map(|n| unsafe { ff::av_q2d((*i.stream(n)).time_base) }).collect()) } }

fn run_demux(input: Input, video: usize, start: f64, bases: Bases, s: Arc<Shared>) {
    let mut done = false;
    let mut sub: Option<(usize, AvCodec)> = None;
    loop {
        let (seek, audio, sub_track) = {
            let mut c = s.core.lock();
            loop {
                if s.stopped() { return }
                if c.seek.is_some() { break }
                let full = c.bytes > QUEUE_BYTES || (c.video.len() > QUEUE_PACKETS && (c.sound == Sound::None || c.audio.len() > QUEUE_PACKETS));
                if !done && !full { break }
                s.wait(&mut c);
            }
            (c.seek.take(), c.audio_track, c.sub_track)
        };
        if let Some(k) = seek {
            let t = ((k.to + start) * 1e6) as i64;
            unsafe { ff::avformat_seek_file(input.ctx, -1, i64::MIN, t, t, ff::AVSEEK_FLAG_BACKWARD) };
            done = false;
            if let Some((_, c)) = &sub { unsafe { ff::avcodec_flush_buffers(c.0) } }
            let mut c = s.core.lock();
            if c.serial == k.serial {
                let from = if k.exact { k.to } else { f64::MIN };
                c.video.push_back(Msg::Flush { serial: k.serial, from });
                c.audio.push_back(Msg::Flush { serial: k.serial, from: k.to });
                s.wake.notify_all();
            }
            continue;
        }
        if sub.as_ref().map(|(i, _)| *i) != sub_track { sub = sub_track.and_then(|i| Some((i, input.decoder(i, None, 1).ok()?.0))) }
        let p = AvPacket::new();
        let code = unsafe { ff::av_read_frame(input.ctx, p.0) };
        let mut c = s.core.lock();
        if c.seek.is_some() { continue }
        if code < 0 {
            if code == ff::AVERROR(ff::EAGAIN) { continue }
            done = true;
            c.video.push_back(Msg::End);
            c.audio.push_back(Msg::End);
        } else {
            let (i, size) = unsafe { ((*p.0).stream_index as usize, (*p.0).size as usize) };
            if i == video { c.bytes += size; c.video.push_back(Msg::Packet(p)) }
            else if Some(i) == audio && c.sound != Sound::None { c.bytes += size; c.audio.push_back(Msg::Packet(p)) }
            else if let Some((_, codec)) = sub.as_ref().filter(|(n, _)| *n == i) {
                drop(c);
                let cues = subs::decode(codec, &p, bases.0[i], start);
                let mut c = s.core.lock();
                for q in cues { if !c.cues.iter().any(|o| o.start == q.start && o.text == q.text) { c.cues.push(q) } }
                continue;
            } else { continue }
        }
        s.wake.notify_all();
    }
}

/// Takes the next message for a decoder, or `None` when the player closes.
fn next(s: &Shared, pick: fn(&mut Core) -> &mut VecDeque<Msg>) -> Option<Msg> {
    let mut c = s.core.lock();
    loop {
        if s.stopped() { return None }
        if let Some(m) = pick(&mut c).pop_front() {
            if let Msg::Packet(p) = &m { c.bytes = c.bytes.saturating_sub(unsafe { (*p.0).size } as usize) }
            s.wake.notify_all();
            return Some(m);
        }
        s.wait(&mut c);
    }
}

struct VideoThread { codec: AvCodec, soft: Option<Box<dyn FnOnce() -> Result<AvCodec> + Send>>, base: f64, start: f64, step: f64, s: Arc<Shared>, sws: Option<(Sws, [i32; 4])> }

struct Params(*mut ff::AVCodecParameters, ff::AVRational);
unsafe impl Send for Params {}
impl Drop for Params { fn drop(&mut self) { unsafe { ff::avcodec_parameters_free(&mut self.0) } } }

fn cpu_threads() -> i32 { std::thread::available_parallelism().map_or(4, |n| n.get() as i32).clamp(2, 16) }

impl VideoThread {
    fn new(input: &Input, info: &Info, gpu: Option<AvBuffer>, s: Arc<Shared>) -> Result<Self> {
        let (codec, hw) = match input.decoder(info.video, gpu.as_ref(), cpu_threads()) { Err(_) if gpu.is_some() => input.decoder(info.video, None, cpu_threads())?, r => r? };
        // Kept in case the hardware accepts the file and then fails on its first pictures.
        let soft = hw.then(|| unsafe {
            let st = input.stream(info.video);
            let p = Params(ff::avcodec_parameters_alloc(), (*st).time_base);
            ff::avcodec_parameters_copy(p.0, (*st).codecpar);
            Box::new(move || {
                let p = p;
                let codec = ff::avcodec_find_decoder((*p.0).codec_id);
                let c = AvCodec(ff::avcodec_alloc_context3(codec));
                check(ff::avcodec_parameters_to_context(c.0, p.0), "The codec settings are damaged")?;
                (*c.0).pkt_timebase = p.1;
                (*c.0).thread_count = cpu_threads();
                check(ff::avcodec_open2(c.0, codec, ptr::null_mut()), "The decoder cannot start")?;
                Ok(c)
            }) as Box<dyn FnOnce() -> Result<AvCodec> + Send>
        });
        let base = unsafe { ff::av_q2d((*input.stream(info.video)).time_base) };
        Ok(Self { codec, soft, base, start: input.start(), step: 1.0 / if info.fps > 0.0 { info.fps } else { 25.0 }, s, sws: None })
    }

    fn run(mut self) {
        let (mut serial, mut from, mut last) = (0u64, f64::MIN, 0.0f64);
        let (mut out, mut bad) = (0u64, 0u32);
        let mut held: Option<Frame> = None;
        while let Some(m) = next(&self.s.clone(), |c| &mut c.video) {
            let end = matches!(m, Msg::End);
            let sent = match m {
                Msg::Flush { serial: n, from: f } => { unsafe { ff::avcodec_flush_buffers(self.codec.0) }; (serial, from, held) = (n, f, None); continue }
                Msg::Packet(p) => unsafe { ff::avcodec_send_packet(self.codec.0, p.0) },
                Msg::End => unsafe { ff::avcodec_send_packet(self.codec.0, ptr::null()) },
            };
            let mut failed = sent < 0 && sent != ff::AVERROR_EOF;
            loop {
                let f = AvFrame::new();
                let code = unsafe { ff::avcodec_receive_frame(self.codec.0, f.0) };
                if code == ff::AVERROR(ff::EAGAIN) || code == ff::AVERROR_EOF { break }
                if code < 0 { failed = true; break }
                let ts = unsafe { (*f.0).best_effort_timestamp };
                let pts = if ts == ff::AV_NOPTS_VALUE { last + self.step } else { ts as f64 * self.base - self.start };
                last = pts;
                bad = 0;
                let Ok(frame) = self.convert(f, pts, serial) else { continue };
                if out == 0 { self.s.core.lock().hardware = matches!(frame.data, FrameData::Gpu(_)) }
                out += 1;
                // Decoding starts at a key frame, so skip up to the wanted time. Keep the last one in case nothing follows.
                if pts < from - self.step * 0.5 { held = Some(frame); continue }
                held = None;
                if !self.push(frame) { return }
            }
            if failed {
                bad += 1;
                if out == 0 && bad >= 2 && let Some(soft) = self.soft.take() {
                    match soft() {
                        Ok(c) => { self.codec = c; let mut c = self.s.core.lock(); let to = c.clock(Instant::now()); c.start_seek(to, true); self.s.wake.notify_all(); }
                        Err(e) => self.s.core.lock().error = Some(e.0),
                    }
                    bad = 0;
                } else if out == 0 && bad > 200 { self.s.core.lock().error = Some("This video cannot be decoded.".into()) }
            }
            if end {
                if let Some(f) = held.take() && !self.push(f) { return }
                let mut c = self.s.core.lock();
                if c.serial == serial { c.video_done = true; if out == 0 { c.error = Some("This video has no pictures that can be decoded.".into()) } }
            }
        }
    }

    /// Waits for room. Returns false when the player closes.
    fn push(&self, f: Frame) -> bool {
        let mut c = self.s.core.lock();
        loop {
            if self.s.stopped() { return false }
            if c.serial != f.serial { return true }
            if c.frames.len() < READY { c.frames.push_back(f); return true }
            self.s.wait(&mut c);
        }
    }

    fn convert(&mut self, f: AvFrame, pts: f64, serial: u64) -> Result<Frame> {
        use ff::AVPixelFormat::*;
        unsafe {
            let r = &*f.0;
            let (w, h) = (r.width, r.height);
            crate::input::check_size(w, h)?;
            let color = ColorInfo::of(f.0);
            let make = |data| Ok(Frame { pts, width: w as u32, height: h as u32, color, data, serial });
            if r.format == AV_PIX_FMT_D3D12 as i32 { return make(FrameData::Gpu(GpuFrame(f))) }
            let src: ff::AVPixelFormat = std::mem::transmute(r.format);
            let d = &*ff::av_pix_fmt_desc_get(src);
            let rgb = d.flags & (ff::AV_PIX_FMT_FLAG_RGB | ff::AV_PIX_FMT_FLAG_PAL) as u64 != 0;
            let ten = d.comp[0].depth > 8;
            let dst = if rgb { AV_PIX_FMT_RGBA } else if ten { AV_PIX_FMT_P010LE } else { AV_PIX_FMT_NV12 };
            let key = [w, h, r.format, r.color_range as i32];
            if self.sws.as_ref().is_none_or(|(_, k)| *k != key) {
                let s = Sws(ff::sws_getContext(w, h, src, w, h, dst, 2 | 0x40000, ptr::null_mut(), ptr::null_mut(), ptr::null()));
                if s.0.is_null() { return Err(Error("This pixel format is not supported.".into())) }
                // Same matrix and range on both sides: only the layout changes, the shader does the colours.
                if !rgb { let t = ff::sws_getCoefficients(1); let full = color.full_range as i32; ff::sws_setColorspaceDetails(s.0, t, full, t, full, 0, 1 << 16, 1 << 16); }
                self.sws = Some((s, key));
            }
            let sws = self.sws.as_ref().unwrap().0.0;
            let (w, h, bytes) = (w as usize, h as usize, 1 + ten as usize);
            let scale = |p: [*mut u8; 4], s: [i32; 4]| check(ff::sws_scale(sws, r.data.as_ptr() as *const *const u8, r.linesize.as_ptr(), 0, h as i32, p.as_ptr(), s.as_ptr()), "The picture cannot be converted");
            if rgb {
                let mut buf = vec![0u8; w * h * 4];
                scale([buf.as_mut_ptr(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut()], [w as i32 * 4, 0, 0, 0])?;
                return make(FrameData::Rgba(buf));
            }
            let row = w.div_ceil(2) * 2 * bytes;
            let (mut y, mut uv) = (vec![0u8; row * h], vec![0u8; row * h.div_ceil(2)]);
            scale([y.as_mut_ptr(), uv.as_mut_ptr(), ptr::null_mut(), ptr::null_mut()], [row as i32, row as i32, 0, 0])?;
            make(FrameData::Planes { y, uv, ten_bit: ten })
        }
    }
}

fn run_audio(codec: AvCodec, base: f64, start: f64, s: Arc<Shared>) {
    let Some(out) = audio::Output::open() else {
        let mut c = s.core.lock();
        c.sound = Sound::None;
        c.audio.clear();
        s.wake.notify_all();
        return;
    };
    let (ch, rate) = (out.channels, out.rate);
    {
        let mut c = s.core.lock();
        let t = c.wall.0;
        out.ring.lock().clear(t);
        c.ring = Some((out.ring.clone(), ch, rate));
        c.sound = Sound::On;
        c.apply();
        s.wake.notify_all();
    }
    let mut swr: Option<(Swr, [i32; 3])> = None;
    let mut stretch = audio::Stretch::new(ch as usize, rate);
    let (mut serial, mut from) = (0u64, 0.0f64);
    let mut buf: Vec<f32> = Vec::new();
    while let Some(m) = next(&s, |c| &mut c.audio) {
        match m {
            Msg::Flush { serial: n, from: f } => { unsafe { ff::avcodec_flush_buffers(codec.0) }; (serial, from, swr) = (n, f, None); stretch.reset(); continue }
            Msg::Packet(p) => { unsafe { ff::avcodec_send_packet(codec.0, p.0) }; }
            Msg::End => { unsafe { ff::avcodec_send_packet(codec.0, ptr::null()) }; }
        }
        loop {
            let f = AvFrame::new();
            let code = unsafe { ff::avcodec_receive_frame(codec.0, f.0) };
            if code == ff::AVERROR_EOF {
                if s.core.lock().serial == serial { out.ring.lock().ended = true }
                break;
            }
            if code < 0 { break }
            let Some(n) = (unsafe { resample(&mut swr, f.0, ch, rate, &mut buf) }) else { continue };
            let ts = unsafe { (*f.0).best_effort_timestamp };
            let mut data = &buf[..n * ch as usize];
            let (mut pts, len) = (ts as f64 * base - start, n as f64 / rate as f64);
            if ts != ff::AV_NOPTS_VALUE && pts < from {
                // Sound before the wanted time is cut off.
                let cut = (((from - pts) * rate as f64) as usize).min(n);
                data = &data[cut * ch as usize..];
                pts += cut as f64 / rate as f64;
            }
            if data.is_empty() { continue }
            let mut c = s.core.lock();
            loop {
                if s.stopped() { return }
                if c.serial != serial { break }
                if out.ring.lock().seconds(ch, rate) < 0.35 { break }
                if c.running() { s.wake.wait_for(&mut c, Duration::from_millis(40)); } else { s.wait(&mut c) }
            }
            if c.serial != serial { break }
            let speed = c.speed;
            let mut ring = out.ring.lock();
            let end = ring.end_time();
            let pts = if ts == ff::AV_NOPTS_VALUE { end } else { pts };
            // Gaps become silence, so sound stays in step with the picture.
            let gap = pts - end;
            if gap > 0.03 && gap < 30.0 { let quiet = vec![0.0; (gap / speed * rate as f64) as usize * ch as usize]; ring.push(&quiet, pts) }
            let end = pts + data.len() as f64 / ch as f64 / rate as f64;
            debug_assert!(len >= 0.0);
            if (speed - 1.0).abs() < 0.01 { ring.push(data, end) } else { let mut o = Vec::new(); stretch.run(data, speed, &mut o); ring.push(&o, end) }
        }
    }
}

/// Converts to interleaved floats at the sound card's rate. Returns the number of samples per channel.
unsafe fn resample(swr: &mut Option<(Swr, [i32; 3])>, f: *mut ff::AVFrame, ch: u16, rate: u32, buf: &mut Vec<f32>) -> Option<usize> {
    unsafe {
        let r = &mut *f;
        let key = [r.sample_rate, r.format, r.ch_layout.nb_channels];
        if swr.as_ref().is_none_or(|(_, k)| *k != key) {
            let mut layout: ff::AVChannelLayout = std::mem::zeroed();
            ff::av_channel_layout_default(&mut layout, ch as i32);
            if r.ch_layout.order == ff::AVChannelOrder::AV_CHANNEL_ORDER_UNSPEC { ff::av_channel_layout_default(&mut r.ch_layout, key[2]) }
            let mut p = ptr::null_mut();
            let ok = ff::swr_alloc_set_opts2(&mut p, &layout, ff::AVSampleFormat::AV_SAMPLE_FMT_FLT, rate as i32, &r.ch_layout, std::mem::transmute::<i32, ff::AVSampleFormat>(r.format), r.sample_rate, 0, ptr::null_mut());
            let s = Swr(p);
            if ok < 0 || ff::swr_init(s.0) < 0 { return None }
            *swr = Some((s, key));
        }
        let s = swr.as_ref()?.0.0;
        let room = ff::swr_get_out_samples(s, r.nb_samples).max(0) as usize;
        buf.resize(room * ch as usize, 0.0);
        let o = buf.as_mut_ptr() as *mut u8;
        let n = ff::swr_convert(s, &o, room as i32, r.extended_data as *const *const u8, r.nb_samples);
        (n >= 0).then_some(n as usize)
    }
}
