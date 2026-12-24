//! What all parts of the app and its worker threads use together.
use crate::tex::Textures;
use eframe::egui;
use files::{Entry, Kind};
use parking_lot::{Condvar, Mutex};
use render::Gpu;
use std::{collections::HashMap, ffi::OsStr, path::{Path, PathBuf}, sync::{Arc, OnceLock, atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed}}, time::{Duration, Instant}};
use storage::ThumbCache;

/// One file in the files pane.
pub struct Item {
    /// Stays the same while the file is unchanged, also after a refresh.
    pub id: u64,
    pub dir: Arc<Path>,
    pub name: Box<OsStr>,
    pub size: u64,
    pub modified: u64,
    pub kind: Kind,
    pub online_only: bool,
    pub dims: OnceLock<Option<(u32, u32)>>,
    pub taken: OnceLock<Option<Box<str>>>,
}
impl Item {
    pub fn new(dir: Arc<Path>, e: Entry) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { id: NEXT.fetch_add(1, Relaxed), dir, name: e.name, size: e.size, modified: e.modified, kind: e.kind, online_only: e.online_only, dims: OnceLock::new(), taken: OnceLock::new() }
    }
    pub fn path(&self) -> PathBuf { self.dir.join(&*self.name) }
    pub fn label(&self) -> std::borrow::Cow<'_, str> { self.name.to_string_lossy() }
    pub fn ext(&self) -> String { Path::new(&self.name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default() }
}
pub type Items = Arc<Vec<Arc<Item>>>;

/// Limits how many reads run at once on one drive or share.
pub struct Gate { state: Mutex<GateState>, free: Condvar, network: bool }
struct GateState { active: Vec<Instant>, limit: usize, urgent: usize, average: f32 }
pub struct Pass<'a> { gate: &'a Gate, start: Instant }
impl Gate {
    fn new(network: bool) -> Self { Self { state: Mutex::new(GateState { active: Vec::new(), limit: if network { 4 } else { 64 }, urgent: 0, average: 0.0 }), free: Condvar::new(), network } }
    /// Urgent reads, for the file on screen, go before all others.
    pub fn enter(&self, urgent: bool) -> Pass<'_> {
        let mut s = self.state.lock();
        if urgent { s.urgent += 1 }
        while s.active.len() >= s.limit || (!urgent && self.network && s.urgent > 0) { self.free.wait(&mut s) }
        if urgent { s.urgent -= 1 }
        let start = Instant::now();
        s.active.push(start);
        Pass { gate: self, start }
    }
    /// How long the slowest running read has taken so far.
    pub fn waiting(&self) -> Duration { self.state.lock().active.iter().map(Instant::elapsed).max().unwrap_or_default() }
}
impl Drop for Pass<'_> {
    fn drop(&mut self) {
        let mut s = self.gate.state.lock();
        if let Some(i) = s.active.iter().position(|t| *t == self.start) { s.active.swap_remove(i); }
        if self.gate.network {
            // A share that answers slowly gets fewer reads at once.
            s.average = s.average * 0.8 + self.start.elapsed().as_secs_f32() * 0.2;
            s.limit = if s.average > 4.0 { 1 } else if s.average > 1.5 { 2 } else { 4 };
        }
        self.gate.free.notify_all();
    }
}

/// A drive or network share. Each has its own workers, so one that does not answer cannot hold up the others.
pub struct Source { pub network: bool, pub gate: Gate, pub thumbs: crate::thumbs::Queue, pub views: crate::load::Queue }

pub struct Shared {
    pub ctx: egui::Context,
    pub gpu: Gpu,
    pub textures: Textures,
    pub cache: ThumbCache,
    pub closing: Arc<AtomicBool>,
    /// While a video plays, background work waits.
    pub playing: AtomicBool,
    /// Worker jobs running now.
    pub busy: AtomicUsize,
    sources: Mutex<HashMap<String, Arc<Source>>>,
    pub thumb_done: crossbeam_channel::Sender<crate::thumbs::Done>,
    pub view_done: crossbeam_channel::Sender<crate::load::Done>,
}
pub struct Busy<'a>(&'a Shared);
impl Drop for Busy<'_> { fn drop(&mut self) { self.0.busy.fetch_sub(1, Relaxed); } }

impl Shared {
    pub fn new(ctx: egui::Context, gpu: Gpu, textures: Textures, cache: ThumbCache, thumb_done: crossbeam_channel::Sender<crate::thumbs::Done>, view_done: crossbeam_channel::Sender<crate::load::Done>) -> Self {
        Self { ctx, gpu, textures, cache, closing: Default::default(), playing: AtomicBool::new(false), busy: AtomicUsize::new(0), sources: Default::default(), thumb_done, view_done }
    }
    pub fn work(&self) -> Busy<'_> { self.busy.fetch_add(1, Relaxed); Busy(self) }
    pub fn closing(&self) -> bool { self.closing.load(Relaxed) }

    pub fn source(self: &Arc<Self>, path: &Path) -> Arc<Source> {
        let share = files::share_key(path);
        let key = share.clone().unwrap_or_else(|| path.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).unwrap_or_default());
        self.sources.lock().entry(key).or_insert_with(|| {
            let s = Arc::new(Source { network: share.is_some(), gate: Gate::new(share.is_some()), thumbs: Default::default(), views: Default::default() });
            crate::thumbs::start(self, &s);
            crate::load::start(self, &s);
            s
        }).clone()
    }
    /// Wakes all sleeping workers so they can end.
    pub fn close(&self) {
        self.closing.store(true, Relaxed);
        for s in self.sources.lock().values() { s.thumbs.wake.notify_all(); s.views.wake.notify_all(); }
    }
}

/// Cores for background work. Two stay free for the interface and for video.
pub fn worker_count() -> usize { std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_sub(2).clamp(2, 14) }

pub fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    // Without a thread the job is lost, but the window keeps working.
    let _ = std::thread::Builder::new().name(name.into()).spawn(f);
}
