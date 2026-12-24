//! The files of the current folder: read, sorted and filtered away from the interface.
use crate::shared::*;
use crossbeam_channel::{Receiver, Sender, unbounded};
use files::{Cancel, Kind, Watcher, natural_cmp};
use parking_lot::Mutex;
use rayon::prelude::*;
use std::{cmp::Ordering, collections::HashMap, ffi::OsStr, path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}}, time::{Duration, Instant}};
use storage::SortBy;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Spec { pub sort: SortBy, pub descending: bool, pub text: String, pub kind: Option<Kind>, pub everything: bool }

#[derive(PartialEq, Clone, Debug)]
pub enum State { Loading, Done, Failed(String) }

enum Msg { List { round: u64, all: Items, list: Items, found: usize, end: Option<Result<(), String>> }, Sorted { round: u64, spec: Spec, list: Items }, Watcher(u64, Watcher), Changed(u64) }

pub struct Listing {
    pub folder: PathBuf,
    pub recursive: bool,
    pub list: Items,
    pub state: State,
    pub found: usize,
    pub last_news: Instant,
    pub spec: Spec,
    all: Items,
    shown_spec: Spec,
    round: u64,
    cancel: Cancel,
    /// Set when the user has seen enough: keep what was found.
    enough: Arc<AtomicBool>,
    pub paused: Arc<AtomicBool>,
    changed: Option<Instant>,
    _watcher: Option<Watcher>,
    now: Arc<Mutex<Spec>>,
    tx: Sender<Msg>, rx: Receiver<Msg>,
}

pub fn sorted(all: &[Arc<Item>], s: &Spec) -> Items {
    let words: Vec<String> = s.text.to_lowercase().split_whitespace().map(Into::into).collect();
    let mut v: Vec<Arc<Item>> = all.par_iter().filter(|i| {
        let kind = match s.kind { None => s.everything || i.kind != Kind::Other, Some(k) => i.kind == k };
        kind && (words.is_empty() || { let n = i.label().to_lowercase(); words.iter().all(|w| n.contains(w)) })
    }).cloned().collect();
    let name = |a: &Item, b: &Item| natural_cmp(&a.name, &b.name).then_with(|| a.dir.cmp(&b.dir));
    // Files without the wanted detail go last in both directions.
    fn last<T: Ord>(a: Option<T>, b: Option<T>, down: bool) -> Ordering { match (a, b) { (Some(a), Some(b)) => if down { b.cmp(&a) } else { a.cmp(&b) }, (a, b) => b.is_some().cmp(&a.is_some()) } }
    let d = s.descending;
    let turn = |o: Ordering| if d { o.reverse() } else { o };
    v.par_sort_unstable_by(|a, b| match s.sort {
        SortBy::Name => turn(name(a, b)),
        SortBy::Modified => turn(a.modified.cmp(&b.modified)).then_with(|| name(a, b)),
        SortBy::Size => turn(a.size.cmp(&b.size)).then_with(|| name(a, b)),
        SortBy::Type => turn(a.ext().cmp(&b.ext())).then_with(|| name(a, b)),
        SortBy::Taken => last(a.taken.get().and_then(|t| t.as_deref()), b.taken.get().and_then(|t| t.as_deref()), d).then_with(|| name(a, b)),
        SortBy::Dimensions => { let px = |i: &Item| i.dims.get().copied().flatten().map(|(w, h)| w as u64 * h as u64); last(px(a), px(b), d).then_with(|| name(a, b)) }
    });
    Arc::new(v)
}

/// Freeing half a million entries takes longer than one frame, so do it elsewhere.
fn free(list: Items) { if list.len() > 2000 { spawn("free", move || drop(list)) } }

impl Listing {
    pub fn new() -> Self {
        let (tx, rx) = unbounded();
        Self { folder: PathBuf::new(), recursive: false, list: Default::default(), state: State::Done, found: 0, last_news: Instant::now(), spec: Spec::default(), all: Default::default(), shown_spec: Spec::default(), round: 0, cancel: Cancel::new(), enough: Default::default(), paused: Default::default(), changed: None, _watcher: None, now: Default::default(), tx, rx }
    }

    pub fn open(&mut self, sh: &Shared, folder: &Path, recursive: bool) {
        self.folder = folder.into();
        self.recursive = recursive;
        free(std::mem::take(&mut self.all));
        free(std::mem::take(&mut self.list));
        self.found = 0;
        self.start(sh);
    }
    /// Reads the folder again and keeps what is still the same.
    pub fn refresh(&mut self, sh: &Shared) { if !self.folder.as_os_str().is_empty() { self.start(sh) } }

    fn start(&mut self, sh: &Shared) {
        self.cancel.cancel();
        self.cancel = Cancel::new();
        self.enough = Default::default();
        let enough = self.enough.clone();
        self.paused = Default::default();
        let paused = self.paused.clone();
        self.round += 1;
        self.state = State::Loading;
        self.changed = None;
        self.last_news = Instant::now();
        *self.now.lock() = self.spec.clone();
        let (round, folder, recursive, cancel, old, now, tx, ctx) = (self.round, self.folder.clone(), self.recursive, self.cancel.clone(), self.all.clone(), self.now.clone(), self.tx.clone(), sh.ctx.clone());
        self._watcher = None;
        spawn("folder", move || {
            let (t, c) = (tx.clone(), ctx.clone());
            // Watching starts first, so no change can be missed.
            let watcher = Watcher::new(&folder, move || { let _ = t.send(Msg::Changed(round)); c.request_repaint_after(Duration::from_millis(450)); });
            if let Some(w) = watcher { let _ = tx.send(Msg::Watcher(round, w)); }
            let same: HashMap<(&Path, &OsStr), &Arc<Item>> = old.iter().map(|i| ((&*i.dir, &*i.name), i)).collect();
            let mut all: Vec<Arc<Item>> = Vec::with_capacity(old.len());
            let mut dir: Arc<Path> = folder.clone().into();
            let (mut sent, mut wait) = (Instant::now(), Duration::ZERO);
            let send = |all: &[Arc<Item>], end: Option<Result<(), String>>| {
                // Let go of the lock before sorting, because the window needs it for every frame.
                let spec = now.lock().clone();
                let list = sorted(all, &spec);
                let _ = tx.send(Msg::List { round, all: if end.is_some() { Arc::new(all.to_vec()) } else { Default::default() }, list, found: all.len(), end });
                ctx.request_repaint();
            };
            let r = files::stream_files(&folder, recursive, &cancel, |d, batch| {
                while paused.load(Relaxed) && !cancel.is_cancelled() { std::thread::sleep(Duration::from_millis(50)) }
                if d != &*dir { dir = d.into() }
                // Lets a test pretend that a folder is much larger than it is.
                #[cfg(feature = "drive")]
                let batch: Vec<files::Entry> = { let n = std::env::var("VIEWPER_REPEAT").ok().and_then(|n| n.parse().ok()).unwrap_or(1); std::iter::repeat_n(batch, n).flatten().collect() };
                for e in batch {
                    all.push(match same.get(&(&*dir, &*e.name)) { Some(o) if o.size == e.size && o.modified == e.modified && o.online_only == e.online_only => (*o).clone(), _ => Arc::new(Item::new(dir.clone(), e)) });
                }
                // Show the first files at once, then less and less often.
                if old.is_empty() && sent.elapsed() >= wait { send(&all, None); sent = Instant::now(); wait = (wait * 2).clamp(Duration::from_millis(100), Duration::from_secs(1)) }
            });
            if !cancel.is_cancelled() || enough.load(Relaxed) { send(&all, Some(r.map_err(|e| e.to_string()))) }
        });
    }

    /// Stops reading and keeps the files found so far.
    pub fn stop(&self) { self.enough.store(true, Relaxed); self.cancel.cancel() }

    /// Takes in what the workers found. Returns true when the list changed.
    pub fn poll(&mut self, sh: &Shared) -> bool {
        let mut new = false;
        for m in self.rx.try_iter().collect::<Vec<_>>() {
            match m {
                Msg::List { round, all, list, found, end } if round == self.round => {
                    free(std::mem::replace(&mut self.list, list));
                    self.found = found;
                    self.last_news = Instant::now();
                    self.shown_spec = self.now.lock().clone();
                    if let Some(r) = end { free(std::mem::replace(&mut self.all, all)); self.state = match r { Ok(()) => State::Done, Err(e) => State::Failed(e) } }
                    new = true;
                }
                Msg::Sorted { round, spec, list } if round == self.round && spec == self.spec => { free(std::mem::replace(&mut self.list, list)); new = true }
                Msg::Watcher(round, w) if round == self.round => self._watcher = Some(w),
                Msg::Changed(round) if round == self.round => { self.changed.get_or_insert_with(Instant::now); }
                _ => {}
            }
        }
        // Programs often write many files in a row, so wait a moment before reading again.
        if self.state != State::Loading && self.changed.is_some_and(|t| t.elapsed() > Duration::from_millis(400)) { self.refresh(sh) }
        if self.state != State::Loading && self.shown_spec != self.spec { self.resort(sh) } else { *self.now.lock() = self.spec.clone() }
        new
    }

    /// Sorts and filters again without reading the folder.
    pub fn resort(&mut self, sh: &Shared) {
        self.shown_spec = self.spec.clone();
        *self.now.lock() = self.spec.clone();
        let (round, spec, all, tx, ctx) = (self.round, self.spec.clone(), self.all.clone(), self.tx.clone(), sh.ctx.clone());
        spawn("sort", move || { let list = sorted(&all, &spec); let _ = tx.send(Msg::Sorted { round, spec, list }); ctx.request_repaint(); });
    }
    /// All files, before the filter.
    pub fn everything(&self) -> &Items { &self.all }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(name: &str, size: u64, modified: u64) -> Arc<Item> {
        Arc::new(Item::new(Path::new(r"C:\x").into(), files::Entry { name: OsStr::new(name).into(), size, modified, kind: files::kind_of(OsStr::new(name)), online_only: false }))
    }
    fn names(l: &Items) -> Vec<String> { l.iter().map(|i| i.label().into_owned()).collect() }
    #[test]
    fn sorts_and_filters() {
        let all = [item("b10.jpg", 5, 1), item("b2.jpg", 9, 3), item("a.txt", 1, 2), item("c.mp4", 7, 0)];
        let s = Spec::default();
        assert_eq!(names(&sorted(&all, &s)), ["b2.jpg", "b10.jpg", "c.mp4"]);
        assert_eq!(names(&sorted(&all, &Spec { everything: true, sort: SortBy::Size, descending: true, ..s.clone() })), ["b2.jpg", "c.mp4", "b10.jpg", "a.txt"]);
        assert_eq!(names(&sorted(&all, &Spec { text: "JPG b1".into(), ..s.clone() })), ["b10.jpg"]);
        assert_eq!(names(&sorted(&all, &Spec { kind: Some(Kind::Video), ..s.clone() })), ["c.mp4"]);
        all[1].dims.set(Some((10, 10))).unwrap();
        for descending in [false, true] { assert_eq!(names(&sorted(&all, &Spec { sort: SortBy::Dimensions, descending, ..s.clone() }))[0], "b2.jpg") }
    }
}
