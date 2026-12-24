//! Plays animations from a small buffer. Short ones stay in memory. Long ones are decoded again from the start to go back.
use crate::{shared::*, tex::Drawable};
use crossbeam_channel::{Receiver, bounded};
use decode::Format;
use render::ImageTexture;
use std::{collections::VecDeque, rc::Rc, sync::Arc, time::{Duration, Instant}};

/// Animations up to this size are kept whole, which makes looping and going back free.
const KEEP_BYTES: u64 = 256 << 20;
const AHEAD: usize = 6;

enum Msg { Start(Option<u32>, Option<usize>), Frame(ImageTexture, Duration), End }
struct Frame { pic: Drawable, time: Duration }

pub struct Anim {
    data: Arc<[u8]>, format: Format,
    rx: Option<Receiver<Msg>>, /** The decoding thread ends when this is dropped. */ alive: Arc<()>,
    kept: Vec<Rc<Frame>>, keep: bool, bytes: u64, complete: bool, index: usize,
    /// Frames to come when they are not all kept. `None` marks the end of a round.
    queue: VecDeque<Option<Rc<Frame>>>,
    current: Option<Rc<Frame>>, since: Instant, count: usize,
    loops: Option<u32>, rounds: u32, pub finished: bool, pub paused: bool, pub speed: f32,
    /// How many frames the file says it has.
    total: Option<usize>,
    /// Lasts long enough for a progress bar to be useful.
    pub long: bool,
    /// Waiting for the frame `index` after a jump.
    jump: bool,
    /// Frame under the pointer while the progress bar is dragged, and whether to play on afterwards.
    drag: Option<(usize, bool)>,
}

/// Decodes on its own thread, beginning with frame `skip`.
fn start(sh: &Arc<Shared>, data: Arc<[u8]>, format: Format, mut skip: usize, alive: &Arc<()>) -> Receiver<Msg> {
    let (tx, rx) = bounded(AHEAD);
    let (sh, alive) = (sh.clone(), Arc::downgrade(alive));
    spawn("animation", move || {
        let _busy = sh.work();
        let Ok(Some(mut a)) = decode::open_animation(data, format) else { return };
        if tx.send(Msg::Start(a.loops(), a.total())).is_err() { return }
        // Sending fails, and ends this thread, when the viewer moves on or has all frames.
        loop {
            let mut any = false;
            while let Ok(Some((p, t))) = a.next() {
                any = true;
                if sh.closing() || alive.strong_count() == 0 { return }
                if skip > 0 { skip -= 1; continue }
                let Some(tex) = sh.gpu.upload(p.w, p.h, &p.rgba, p.opaque) else { return };
                if tx.send(Msg::Frame(tex, t)).is_err() { return }
            }
            skip = 0;
            if !any || tx.send(Msg::End).is_err() || a.rewind().is_err() { return }
        }
    });
    rx
}

impl Anim {
    pub fn new(sh: &Arc<Shared>, data: Arc<[u8]>, format: Format) -> Self {
        let alive = Arc::new(());
        let rx = start(sh, data.clone(), format, 0, &alive);
        Self { data, format, alive, total: None, long: false, jump: false, drag: None, rx: Some(rx), kept: Vec::new(), keep: true, bytes: 0, complete: false, index: 0, queue: VecDeque::new(), current: None, since: Instant::now(), count: 0, loops: None, rounds: 0, finished: false, paused: false, speed: 1.0 }
    }

    fn fill(&mut self, sh: &Shared) {
        while self.keep || self.queue.len() < AHEAD {
            let Some(m) = self.rx.as_ref().and_then(|r| r.try_recv().ok()) else { break };
            match m {
                Msg::Start(l, n) => (self.loops, self.total) = (l, n),
                Msg::Frame(t, time) => {
                    self.bytes += t.bytes();
                    self.long |= self.total.is_some_and(|n| time * n as u32 >= Duration::from_secs(2));
                    let f = Rc::new(Frame { pic: Drawable::new(&sh.textures, t), time });
                    if self.keep { self.kept.push(f) } else { self.queue.push_back(Some(f)) }
                    if self.keep && self.bytes > KEEP_BYTES {
                        self.keep = false;
                        self.queue = self.kept.drain(..).skip(if self.current.is_some() { self.index + 1 } else { 0 }).map(Some).collect();
                    }
                }
                Msg::End if self.keep => { self.complete = true; self.count = self.kept.len(); self.rx = None }
                Msg::End => self.queue.push_back(None),
            }
        }
    }
    fn round(&mut self) { self.rounds += 1; if self.loops.is_some_and(|l| self.rounds >= l) { self.finished = true; self.paused = true } }
    /// The next frame, or `None` while it is still being decoded.
    fn next(&mut self) -> Option<Rc<Frame>> {
        if self.keep {
            let i = if self.current.is_none() { 0 } else if self.index + 1 < self.kept.len() { self.index + 1 } else if self.complete { self.round(); if self.finished { return None } 0 } else { return None };
            let f = self.kept.get(i)?.clone();
            self.index = i;
            return Some(f);
        }
        match self.queue.pop_front()? { Some(f) => { self.index += 1; Some(f) } None => { self.count = self.index + 1; self.index = 0; self.round(); if self.finished { None } else { self.queue.pop_front().flatten() } } }
    }

    /// Moves on when it is time. Returns when to look again.
    pub fn tick(&mut self, sh: &Shared) -> Option<Duration> {
        self.fill(sh);
        let now = Instant::now();
        if self.jump {
            match self.queue.pop_front() { Some(Some(f)) => { self.current = Some(f); self.since = now; self.jump = false } Some(None) => { self.index = 0; return Some(Duration::ZERO) } None => return Some(Duration::from_millis(10)) }
        }
        if self.current.is_none() { self.current = self.next(); self.since = now; if self.current.is_none() { return self.rx.as_ref().map(|_| Duration::from_millis(10)) } }
        if self.paused { return None }
        // Skip several at once if the window was hidden for a while, but never more than one second's worth.
        if now - self.since > Duration::from_secs(1) + self.length() { self.since = now - self.length() }
        while now - self.since >= self.length() {
            let step = self.length();
            match self.next() { Some(f) => { self.current = Some(f); self.since += step } None => { if !self.finished { self.since = now - step; return Some(Duration::from_millis(5)) } return None } }
        }
        Some(self.length() - (now - self.since))
    }
    fn length(&self) -> Duration { self.current.as_ref().map_or(Duration::ZERO, |f| f.time.div_f32(self.speed)) }

    pub fn picture(&self) -> Option<&Drawable> { self.current.as_ref().map(|f| &f.pic) }
    /// Frame number from 1, and how many there are once that is known.
    pub fn position(&self) -> (usize, Option<usize>) { (self.drag.map_or(self.index, |d| d.0) + 1, (self.count > 0).then_some(self.count).or(self.total)) }
    pub fn toggle(&mut self) { if self.finished { self.finished = false; self.rounds = 0; self.current = None; self.paused = false } else { self.paused = !self.paused } self.since = Instant::now() }
    /// Goes to a frame, counted from 0.
    fn seek(&mut self, sh: &Arc<Shared>, n: usize) {
        let n = self.position().1.map_or(n, |all| n.min(all.saturating_sub(1)));
        (self.finished, self.rounds, self.since) = (false, 0, Instant::now());
        if self.keep {
            if let Some(last) = self.kept.len().checked_sub(1) { self.index = n.min(last); self.current = Some(self.kept[self.index].clone()) }
            return;
        }
        self.queue.clear();
        self.alive = Arc::new(());
        self.rx = Some(start(sh, self.data.clone(), self.format, n, &self.alive));
        (self.index, self.jump) = (n, true);
    }
    /// The progress bar is held at `part` of its length. Frames in memory follow at once, others when it is let go.
    pub fn drag(&mut self, sh: &Arc<Shared>, part: f32) {
        let Some(all) = self.position().1 else { return };
        let n = (part * (all.max(1) - 1) as f32).round() as usize;
        let go_on = self.drag.map_or(!self.paused, |d| d.1);
        self.drag = Some((n, go_on));
        self.paused = true;
        if self.keep && n != self.index { self.seek(sh, n) }
    }
    pub fn release(&mut self, sh: &Arc<Shared>) {
        let Some((n, go_on)) = self.drag.take() else { return };
        if !self.keep { self.seek(sh, n) }
        self.paused = !go_on;
        self.since = Instant::now();
    }
    pub fn dragging(&self) -> bool { self.drag.is_some() }
    pub fn step(&mut self, sh: &Arc<Shared>, forward: bool) {
        self.paused = true;
        self.fill(sh);
        if self.jump { return }
        if forward { self.finished = false; self.rounds = 0; if let Some(f) = self.next() { self.current = Some(f) } }
        else if self.keep && !self.kept.is_empty() { self.index = if self.index > 0 { self.index - 1 } else if self.complete { self.kept.len() - 1 } else { 0 }; self.current = Some(self.kept[self.index].clone()) }
        else { let back = self.index.checked_sub(1).or(self.position().1.map(|n| n.saturating_sub(1))).unwrap_or(0); self.seek(sh, back) }
    }
}
